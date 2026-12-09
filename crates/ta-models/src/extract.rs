//! Safe extraction of model archives (lot 2.1).
//!
//! sherpa-onnx publishes its models as `.tar.bz2` release assets. Once the
//! [`Downloader`](crate::download::Downloader) has checked an archive (size
//! and SHA-256 when the catalog knows them), [`extract`] unpacks it into an
//! empty staging directory; the downloader then moves the result into the
//! model directory and deletes the archive.
//!
//! Supported formats ([`ArchiveKind`]): `.tar.bz2`, `.tar.gz` / `.tgz` and
//! `.zip` (stored or deflate entries).
//!
//! The archive is treated as untrusted input, even from an official host:
//! - **paths**: relative, `/`-separated, no empty / `.` / `..` segment, no
//!   drive letter, `:` or `\`, no control character, no character or name
//!   that Windows refuses (`<>"|?*`, `CON`, `NUL`, `COM1`..., trailing dot or
//!   space). Two paths that differ only by case are refused (they would
//!   overwrite each other on Windows and macOS). A leading `./` is ignored.
//! - **links** are never created on disk: a symbolic or hard link whose
//!   target is a regular file already extracted from the same archive is
//!   materialised as a copy (works on Windows without privileges); any other
//!   link (absolute, escaping the archive, dangling, to a directory) is
//!   refused. Device, FIFO and sparse entries are refused.
//! - **size**: the uncompressed bytes written may not exceed
//!   [`extraction_cap`] = [`EXTRACT_SIZE_FACTOR`] × max(`est_size_mb`,
//!   archive size), and never less than [`EXTRACT_MIN_CAP`]; at most
//!   [`MAX_ENTRIES`] entries. This stops decompression bombs long before the
//!   disk fills up while leaving ample room for the int8 ONNX exports (whose
//!   compression ratio is close to 1).
//! - **cancellation** is checked between buffers; the caller removes the
//!   staging directory on any error.

use std::cell::Cell;
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, BufReader, Read, Write};
use std::path::Path;
use std::rc::Rc;

use sha2::{Digest, Sha256};

use crate::download::{CancelToken, DownloadError, ManifestFile, checked, hex, io_err};

const MIB: u64 = 1024 * 1024;
const BUFFER_SIZE: usize = 256 * 1024;

/// Multiplier applied to the expected size to get the extraction cap.
pub const EXTRACT_SIZE_FACTOR: u64 = 4;
/// Lowest extraction cap, whatever the expected size (small models, tests).
pub const EXTRACT_MIN_CAP: u64 = 64 * MIB;
/// Maximum number of entries (files, directories, links) in an archive.
pub const MAX_ENTRIES: usize = 100_000;
/// Longest symbolic link target read from a zip entry.
const MAX_LINK_TARGET: u64 = 4096;

/// Archive formats the downloader extracts after download.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveKind {
    /// `.tar.bz2` (sherpa-onnx release assets).
    TarBz2,
    /// `.tar.gz` or `.tgz`.
    TarGz,
    /// `.zip`.
    Zip,
}

impl ArchiveKind {
    /// Format of a catalog file from its path suffix (case-insensitive);
    /// `None` for a plain file, which is kept as is.
    pub fn from_path(path: &str) -> Option<Self> {
        let lower = path.to_ascii_lowercase();
        if lower.ends_with(".tar.bz2") {
            Some(Self::TarBz2)
        } else if lower.ends_with(".tar.gz") || lower.ends_with(".tgz") {
            Some(Self::TarGz)
        } else if lower.ends_with(".zip") {
            Some(Self::Zip)
        } else {
            None
        }
    }
}

/// Maximum uncompressed bytes extracted from an archive of `archive_size`
/// bytes for a model of about `est_size_mb` MB:
/// `EXTRACT_SIZE_FACTOR × max(est_size_mb, archive_size)`, at least
/// `EXTRACT_MIN_CAP`.
pub fn extraction_cap(est_size_mb: Option<u64>, archive_size: u64) -> u64 {
    est_size_mb
        .map_or(0, |mb| mb.saturating_mul(MIB))
        .max(archive_size)
        .saturating_mul(EXTRACT_SIZE_FACTOR)
        .max(EXTRACT_MIN_CAP)
}

/// Extraction progress: compressed bytes read from the archive, uncompressed
/// bytes written.
pub(crate) type ExtractProgress<'a> = &'a mut dyn FnMut(u64, u64);

/// Extracts `archive` into the existing, empty directory `out`. Returns the
/// regular files written (paths relative to `out`, sorted), with their size
/// and SHA-256. On error `out` may hold a partial tree: the caller removes it.
pub(crate) fn extract(
    archive: &Path,
    kind: ArchiveKind,
    out: &Path,
    cap: u64,
    progress: ExtractProgress<'_>,
    cancel: &CancelToken,
) -> Result<Vec<ManifestFile>, DownloadError> {
    let file = File::open(archive).map_err(io_err(archive))?;
    let consumed = Rc::new(Cell::new(0u64));
    let mut sink = Sink {
        archive,
        out,
        cap,
        written: 0,
        entries: 0,
        files: Vec::new(),
        by_path: HashMap::new(),
        folded: HashMap::new(),
        consumed: Rc::clone(&consumed),
        progress,
        cancel,
        buf: vec![0u8; BUFFER_SIZE],
    };
    match kind {
        ArchiveKind::TarBz2 => {
            let counted = Counting {
                inner: file,
                count: consumed,
            };
            extract_tar(bzip2::read::MultiBzDecoder::new(counted), &mut sink)?;
        }
        ArchiveKind::TarGz => {
            let counted = Counting {
                inner: file,
                count: consumed,
            };
            extract_tar(flate2::read::MultiGzDecoder::new(counted), &mut sink)?;
        }
        ArchiveKind::Zip => extract_zip(file, &mut sink)?,
    }
    sink.finish()
}

/// Counts the bytes read through it (compressed bytes of a tar stream).
struct Counting<R> {
    inner: R,
    count: Rc<Cell<u64>>,
}

impl<R: Read> Read for Counting<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.count.set(self.count.get() + n as u64);
        Ok(n)
    }
}

fn extract_tar<R: Read>(reader: R, sink: &mut Sink<'_>) -> Result<(), DownloadError> {
    let mut archive = tar::Archive::new(reader);
    let entries = archive.entries().map_err(|e| sink.read_err(e))?;
    for entry in entries {
        checked(sink.cancel)?;
        let mut entry = entry.map_err(|e| sink.read_err(e))?;
        let kind = entry.header().entry_type();
        if kind.is_pax_global_extensions()
            || kind.is_pax_local_extensions()
            || kind.is_gnu_longname()
            || kind.is_gnu_longlink()
        {
            // Metadata records, already applied by `tar` to the next entry.
            continue;
        }
        let raw = String::from_utf8(entry.path_bytes().into_owned())
            .map_err(|e| sink.bad(format!("non UTF-8 entry name {:?}", e.as_bytes())))?;
        let Some(rel) = sink.entry(&raw)? else {
            continue;
        };
        if kind.is_dir() {
            sink.dir(&rel)?;
        } else if kind.is_file() || kind.is_contiguous() {
            sink.file(&rel, &mut entry)?;
        } else if kind.is_symlink() || kind.is_hard_link() {
            let target = entry
                .link_name_bytes()
                .map(|b| String::from_utf8_lossy(&b).into_owned())
                .unwrap_or_default();
            sink.link(&rel, &target, kind.is_symlink())?;
        } else {
            return Err(sink.bad(format!("unsupported entry type for `{raw}`")));
        }
    }
    Ok(())
}

fn extract_zip(file: File, sink: &mut Sink<'_>) -> Result<(), DownloadError> {
    let mut zip = zip::ZipArchive::new(BufReader::new(file))
        .map_err(|e| sink.read_err(io::Error::other(e)))?;
    for index in 0..zip.len() {
        checked(sink.cancel)?;
        let mut entry = zip
            .by_index(index)
            .map_err(|e| sink.read_err(io::Error::other(e)))?;
        let raw = entry
            .name()
            .map_err(|e| sink.read_err(io::Error::other(e)))?
            .into_owned();
        let compressed = entry.compressed_size();
        if let Some(rel) = sink.entry(&raw)? {
            if entry.is_dir() {
                sink.dir(&rel)?;
            } else if entry.is_symlink() {
                let mut target = String::new();
                (&mut entry)
                    .take(MAX_LINK_TARGET)
                    .read_to_string(&mut target)
                    .map_err(|e| sink.read_err(e))?;
                sink.link(&rel, &target, true)?;
            } else {
                sink.file(&rel, &mut entry)?;
            }
        }
        sink.consumed
            .set(sink.consumed.get().saturating_add(compressed));
    }
    Ok(())
}

/// Shared state of one extraction.
struct Sink<'a> {
    archive: &'a Path,
    out: &'a Path,
    cap: u64,
    /// Uncompressed bytes written so far (overwritten duplicates included).
    written: u64,
    entries: usize,
    files: Vec<ManifestFile>,
    /// Index in `files` of each extracted regular file.
    by_path: HashMap<String, usize>,
    /// Lower-case path → path, for every file and directory (case clashes).
    folded: HashMap<String, String>,
    consumed: Rc<Cell<u64>>,
    progress: ExtractProgress<'a>,
    cancel: &'a CancelToken,
    buf: Vec<u8>,
}

impl Sink<'_> {
    /// Refused or malformed archive content.
    fn bad(&self, message: String) -> DownloadError {
        DownloadError::Io {
            path: self.archive.to_path_buf(),
            source: io::Error::new(io::ErrorKind::InvalidData, message),
        }
    }

    /// Error while reading / decompressing the archive.
    fn read_err(&self, source: io::Error) -> DownloadError {
        DownloadError::Io {
            path: self.archive.to_path_buf(),
            source,
        }
    }

    /// Validates the path of a new entry; `None` for the archive root (`./`).
    fn entry(&mut self, raw: &str) -> Result<Option<String>, DownloadError> {
        self.entries += 1;
        if self.entries > MAX_ENTRIES {
            return Err(self.bad(format!("more than {MAX_ENTRIES} entries")));
        }
        let rel = normalize_entry_path(raw)
            .map_err(|reason| self.bad(format!("unsafe entry `{raw}`: {reason}")))?;
        let Some(rel) = rel else {
            return Ok(None);
        };
        // Every ancestor and the path itself must not clash by case.
        let mut end = 0;
        for segment in rel.split('/') {
            end += segment.len();
            let prefix = &rel[..end];
            let folded = prefix.to_lowercase();
            match self.folded.get(&folded) {
                Some(seen) if seen != prefix => {
                    return Err(self.bad(format!(
                        "entries `{seen}` and `{prefix}` differ only by case"
                    )));
                }
                Some(_) => {}
                None => {
                    self.folded.insert(folded, prefix.to_owned());
                }
            }
            end += 1; // the `/` separator
        }
        Ok(Some(rel))
    }

    fn dir(&mut self, rel: &str) -> Result<(), DownloadError> {
        let path = self.out.join(rel);
        fs::create_dir_all(&path).map_err(io_err(&path))
    }

    fn file(&mut self, rel: &str, reader: &mut dyn Read) -> Result<(), DownloadError> {
        let dest = self.out.join(rel);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).map_err(io_err(parent))?;
        }
        let mut out = File::create(&dest).map_err(io_err(&dest))?;
        let mut hasher = Sha256::new();
        let mut size = 0u64;
        loop {
            checked(self.cancel)?;
            let n = match reader.read(&mut self.buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(self.read_err(e)),
            };
            self.written += n as u64;
            if self.written > self.cap {
                return Err(self.too_large());
            }
            hasher.update(&self.buf[..n]);
            out.write_all(&self.buf[..n]).map_err(io_err(&dest))?;
            size += n as u64;
            (self.progress)(self.consumed.get(), self.written);
        }
        out.sync_all().map_err(io_err(&dest))?;
        self.record(rel, size, hex(&hasher.finalize()));
        Ok(())
    }

    /// Materialises a link to a regular file of the archive as a copy.
    fn link(&mut self, rel: &str, target: &str, symbolic: bool) -> Result<(), DownloadError> {
        let resolved = resolve_link(rel, target, symbolic)
            .filter(|t| t != rel)
            .and_then(|t| self.by_path.get(&t).map(|&i| (t, i)));
        let Some((target_rel, index)) = resolved else {
            return Err(self.bad(format!(
                "link `{rel}` -> `{target}` does not point to a file of the archive"
            )));
        };
        let (size, sha256) = {
            let f = &self.files[index];
            (f.size, f.sha256.clone())
        };
        self.written += size;
        if self.written > self.cap {
            return Err(self.too_large());
        }
        let dest = self.out.join(rel);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).map_err(io_err(parent))?;
        }
        fs::copy(self.out.join(&target_rel), &dest).map_err(io_err(&dest))?;
        self.record(rel, size, sha256);
        (self.progress)(self.consumed.get(), self.written);
        Ok(())
    }

    fn too_large(&self) -> DownloadError {
        self.bad(format!(
            "extracted content exceeds {} MB (limit for this model)",
            self.cap / MIB
        ))
    }

    fn record(&mut self, rel: &str, size: u64, sha256: String) {
        let file = ManifestFile {
            path: rel.to_owned(),
            size,
            sha256,
        };
        match self.by_path.get(rel) {
            // A later entry with the same path replaces the earlier one.
            Some(&i) => self.files[i] = file,
            None => {
                self.by_path.insert(rel.to_owned(), self.files.len());
                self.files.push(file);
            }
        }
    }

    fn finish(self) -> Result<Vec<ManifestFile>, DownloadError> {
        if self.files.is_empty() {
            return Err(self.bad("the archive contains no file".to_owned()));
        }
        let mut files = self.files;
        files.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(files)
    }
}

/// Target of a link, relative to the archive root, if it stays inside it.
/// Symbolic link targets are relative to the link's directory, hard link
/// targets to the archive root.
fn resolve_link(rel: &str, target: &str, symbolic: bool) -> Option<String> {
    if target.is_empty()
        || target.starts_with('/')
        || target.contains(['\\', ':', '\0'])
        || target.chars().any(char::is_control)
    {
        return None;
    }
    let mut parts: Vec<&str> = if symbolic {
        let mut p: Vec<&str> = rel.split('/').collect();
        p.pop();
        p
    } else {
        Vec::new()
    };
    for segment in target.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            s => parts.push(s),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// Normalised relative path of an archive entry; `Ok(None)` for the archive
/// root (`.`, `./`). See the module documentation for the rules.
pub(crate) fn normalize_entry_path(raw: &str) -> Result<Option<String>, &'static str> {
    let mut path = raw;
    while let Some(rest) = path.strip_prefix("./") {
        path = rest;
    }
    let path = path.trim_end_matches('/');
    if path.is_empty() || path == "." {
        return Ok(None);
    }
    if path.starts_with('/') {
        return Err("absolute path");
    }
    for segment in path.split('/') {
        check_segment(segment)?;
    }
    Ok(Some(path.to_owned()))
}

fn check_segment(segment: &str) -> Result<(), &'static str> {
    if segment.is_empty() || segment == "." {
        return Err("empty or `.` path segment");
    }
    if segment == ".." {
        return Err("parent directory (`..`)");
    }
    if segment
        .chars()
        .any(|c| c.is_control() || matches!(c, '\\' | ':' | '<' | '>' | '"' | '|' | '?' | '*'))
    {
        return Err("character not allowed in a file name");
    }
    if segment.ends_with('.') || segment.ends_with(' ') {
        return Err("file name ending with a dot or a space");
    }
    let stem = segment
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit());
    if reserved {
        return Err("reserved device name on Windows");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("ta-extract-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Raw tar entry (bypasses the path checks of `tar::Builder`).
    fn raw_entry(
        builder: &mut tar::Builder<Vec<u8>>,
        name: &str,
        kind: tar::EntryType,
        link: &str,
        data: &[u8],
    ) {
        let mut header = tar::Header::new_old();
        {
            let old = header.as_old_mut();
            old.name[..name.len()].copy_from_slice(name.as_bytes());
            old.linkname[..link.len()].copy_from_slice(link.as_bytes());
        }
        header.set_entry_type(kind);
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        builder.append(&header, data).unwrap();
    }

    fn tar_gz(build: impl FnOnce(&mut tar::Builder<Vec<u8>>)) -> Vec<u8> {
        let mut builder = tar::Builder::new(Vec::new());
        build(&mut builder);
        let tar = builder.into_inner().unwrap();
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gz.write_all(&tar).unwrap();
        gz.finish().unwrap()
    }

    fn run(
        name: &str,
        bytes: &[u8],
        cap: u64,
    ) -> (std::path::PathBuf, Result<Vec<ManifestFile>, DownloadError>) {
        let dir = temp_dir(name);
        let archive = dir.join("a.tar.gz");
        fs::write(&archive, bytes).unwrap();
        let out = dir.join("out");
        fs::create_dir(&out).unwrap();
        let result = extract(
            &archive,
            ArchiveKind::TarGz,
            &out,
            cap,
            &mut |_, _| {},
            &CancelToken::new(),
        );
        (out, result)
    }

    #[test]
    fn archive_kinds() {
        assert_eq!(
            ArchiveKind::from_path("a/b.tar.bz2"),
            Some(ArchiveKind::TarBz2)
        );
        assert_eq!(ArchiveKind::from_path("B.TAR.GZ"), Some(ArchiveKind::TarGz));
        assert_eq!(ArchiveKind::from_path("b.tgz"), Some(ArchiveKind::TarGz));
        assert_eq!(ArchiveKind::from_path("b.zip"), Some(ArchiveKind::Zip));
        assert_eq!(ArchiveKind::from_path("model.onnx"), None);
        assert_eq!(ArchiveKind::from_path("b.bz2"), None);
    }

    #[test]
    fn cap_formula() {
        assert_eq!(extraction_cap(None, 10), EXTRACT_MIN_CAP);
        assert_eq!(extraction_cap(Some(700), 0), 2800 * MIB);
        assert_eq!(extraction_cap(Some(100), 300 * MIB), 1200 * MIB);
        assert_eq!(extraction_cap(Some(u64::MAX), 0), u64::MAX);
    }

    #[test]
    fn entry_paths() {
        for (raw, want) in [
            ("a.onnx", Some("a.onnx")),
            ("./dir/a.onnx", Some("dir/a.onnx")),
            ("dir/", Some("dir")),
            ("./", None),
            (".", None),
            ("tokenizer/vocab.json", Some("tokenizer/vocab.json")),
        ] {
            assert_eq!(normalize_entry_path(raw).unwrap().as_deref(), want, "{raw}");
        }
        for bad in [
            "../evil",
            "a/../../evil",
            "/etc/passwd",
            "C:/x",
            "a\\..\\x",
            "a//b",
            "a/./b",
            "con.txt",
            "dir/LPT1",
            "x.",
            "x ",
            "a?b",
            "a\u{1}b",
        ] {
            assert!(normalize_entry_path(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn link_resolution() {
        assert_eq!(resolve_link("d/l", "f", true).as_deref(), Some("d/f"));
        assert_eq!(resolve_link("d/l", "../f", true).as_deref(), Some("f"));
        assert_eq!(resolve_link("d/l", "../../f", true), None);
        assert_eq!(resolve_link("l", "/etc/passwd", true), None);
        assert_eq!(resolve_link("d/l", "./d/f", false).as_deref(), Some("d/f"));
        assert_eq!(resolve_link("d/l", "../f", false), None);
    }

    #[test]
    fn extracts_files_dirs_and_internal_links() {
        let bytes = tar_gz(|b| {
            raw_entry(b, "./", tar::EntryType::Directory, "", b"");
            raw_entry(b, "pkg/", tar::EntryType::Directory, "", b"");
            raw_entry(b, "pkg/a.bin", tar::EntryType::Regular, "", b"hello");
            raw_entry(b, "pkg/sym", tar::EntryType::Symlink, "a.bin", b"");
            raw_entry(b, "pkg/hard", tar::EntryType::Link, "pkg/a.bin", b"");
        });
        let (out, result) = run("links", &bytes, EXTRACT_MIN_CAP);
        let files = result.unwrap();
        let paths: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["pkg/a.bin", "pkg/hard", "pkg/sym"]);
        assert!(files.iter().all(|f| f.size == 5));
        for p in paths {
            let path = out.join(p);
            assert!(!path.symlink_metadata().unwrap().file_type().is_symlink());
            assert_eq!(fs::read(path).unwrap(), b"hello");
        }
    }

    #[test]
    fn refuses_links_leaving_the_archive() {
        for (link, kind) in [
            ("../outside", tar::EntryType::Symlink),
            ("/etc/passwd", tar::EntryType::Symlink),
            ("missing", tar::EntryType::Symlink),
            ("../x", tar::EntryType::Link),
        ] {
            let bytes = tar_gz(|b| {
                raw_entry(b, "a.bin", tar::EntryType::Regular, "", b"x");
                raw_entry(b, "l", kind, link, b"");
            });
            let (_, result) = run("badlink", &bytes, EXTRACT_MIN_CAP);
            let err = result.unwrap_err();
            assert!(err.to_string().contains("does not point"), "{link}: {err}");
        }
    }

    #[test]
    fn refuses_devices_and_case_clashes() {
        let fifo = tar_gz(|b| raw_entry(b, "p", tar::EntryType::Fifo, "", b""));
        assert!(run("fifo", &fifo, EXTRACT_MIN_CAP).1.is_err());
        let clash = tar_gz(|b| {
            raw_entry(b, "Dir/a", tar::EntryType::Regular, "", b"1");
            raw_entry(b, "dir/b", tar::EntryType::Regular, "", b"2");
        });
        let err = run("clash", &clash, EXTRACT_MIN_CAP).1.unwrap_err();
        assert!(err.to_string().contains("only by case"), "{err}");
        let empty = tar_gz(|b| raw_entry(b, "d/", tar::EntryType::Directory, "", b""));
        assert!(run("empty", &empty, EXTRACT_MIN_CAP).1.is_err());
    }

    #[test]
    fn stops_at_the_size_cap() {
        let data = vec![0u8; 300_000];
        let bytes = tar_gz(|b| raw_entry(b, "zeros.bin", tar::EntryType::Regular, "", &data));
        assert!(bytes.len() < 10_000, "compresses well");
        let (_, result) = run("cap", &bytes, 100_000);
        let err = result.unwrap_err();
        assert!(err.to_string().contains("exceeds"), "{err}");
        let (_, ok) = run("cap-ok", &bytes, 300_000);
        assert_eq!(ok.unwrap()[0].size, 300_000);
    }

    #[test]
    fn refuses_corrupt_archives() {
        let mut bytes =
            tar_gz(|b| raw_entry(b, "a.bin", tar::EntryType::Regular, "", &[7u8; 50_000]));
        let mid = bytes.len() / 2;
        bytes.truncate(mid);
        assert!(run("corrupt", &bytes, EXTRACT_MIN_CAP).1.is_err());
    }

    #[test]
    fn cancels_in_the_middle_of_a_file() {
        let data = vec![1u8; 3 * BUFFER_SIZE];
        let bytes = tar_gz(|b| raw_entry(b, "big.bin", tar::EntryType::Regular, "", &data));
        let dir = temp_dir("cancel");
        let archive = dir.join("a.tar.gz");
        fs::write(&archive, &bytes).unwrap();
        let out = dir.join("out");
        fs::create_dir(&out).unwrap();
        let cancel = CancelToken::new();
        let c = cancel.clone();
        let mut last_written = 0;
        let err = extract(
            &archive,
            ArchiveKind::TarGz,
            &out,
            EXTRACT_MIN_CAP,
            &mut |_, written| {
                last_written = written;
                c.cancel();
            },
            &cancel,
        )
        .unwrap_err();
        assert!(matches!(err, DownloadError::Cancelled), "{err}");
        assert!(last_written > 0 && last_written < data.len() as u64);
    }
}
