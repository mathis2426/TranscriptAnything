//! The ffmpeg sidecar (LGPL build), downloaded on demand (ADR-010) to decode
//! local audio and video files.
//!
//! Official source (Windows, the reference platform): `github.com/FFmpeg-Builds/FFmpeg-Builds`
//! (BtbN auto-builds), `latest/ffmpeg-n9.1-latest-win64-lgpl-shared-9.1.zip`,
//! checksum `checksums.sha256` of the release, LGPL-2.1-or-later (`lgpl`
//! variant: no GPL-only or non-free library). Linux and macOS use the
//! system ffmpeg found on the `PATH`.
//!
//! The download goes through [`Downloader`] (host allow-list, resume,
//! SHA-256). The checksum file comes from the same release: it detects
//! corruption and truncation, not a compromised release (pin a `sha256` with
//! [`SidecarSource::with_sha256`] for that).
//!
//! Layout of the sidecar directory:
//! ```text
//! <dir>/ffmpeg/ffmpeg.exe, ffprobe.exe, *.dll, LICENSE.txt
//! <dir>/sidecars.json        (installed versions)
//! <dir>/.downloads/          (resumable downloads)
//! ```

use std::collections::BTreeMap;
use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use ta_models::download::{CancelToken, Downloader, Expected, Progress, parse_checksum_file};

use crate::error::MediaError;
use crate::ffmpeg::{Ffmpeg, first_line};

/// Manifest of installed sidecars.
pub const SIDECAR_MANIFEST: &str = "sidecars.json";
/// Refuse archives that inflate beyond this (zip bombs).
const MAX_EXTRACTED_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const CHECKSUM_FILE_LIMIT: u64 = 1024 * 1024;

/// A sidecar program.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SidecarKind {
    Ffmpeg,
}

impl SidecarKind {
    pub const ALL: [SidecarKind; 1] = [SidecarKind::Ffmpeg];

    /// Directory name and program name.
    pub fn name(self) -> &'static str {
        match self {
            SidecarKind::Ffmpeg => "ffmpeg",
        }
    }

    /// Executable file name on this platform.
    pub fn exe_name(self) -> String {
        format!("{}{}", self.name(), std::env::consts::EXE_SUFFIX)
    }

    /// Arguments printing the version.
    fn version_args(self) -> &'static [&'static str] {
        match self {
            SidecarKind::Ffmpeg => &["-hide_banner", "-version"],
        }
    }

    /// Licence of the official build (for the About screen).
    pub fn license(self) -> &'static str {
        match self {
            SidecarKind::Ffmpeg => {
                "LGPL-2.1-or-later (build « lgpl » sans --enable-gpl ni --enable-nonfree)"
            }
        }
    }
}

impl fmt::Display for SidecarKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// How the downloaded asset is packaged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Packaging {
    /// The asset is the executable itself.
    Executable,
    /// A zip holding the executable (and libraries / licence for ffmpeg).
    Zip,
}

/// Where a sidecar comes from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SidecarSource {
    pub kind: SidecarKind,
    pub url: String,
    /// File name of the asset (looked up in the checksum file).
    pub asset: String,
    /// Checksum file of the release (`sha256sum` format or similar).
    pub checksums_url: Option<String>,
    /// Pinned SHA-256: wins over `checksums_url`.
    pub sha256: Option<String>,
    pub packaging: Packaging,
}

const GITHUB: &str = "https://github.com";
const FFMPEG_BRANCH: &str = "9.1";

impl SidecarSource {
    /// Official source for this platform.
    pub fn official(kind: SidecarKind) -> Result<Self, MediaError> {
        Self::official_for(kind, std::env::consts::OS, std::env::consts::ARCH)
    }

    /// Official source for `os` / `arch` (`std::env::consts` values).
    pub fn official_for(kind: SidecarKind, os: &str, arch: &str) -> Result<Self, MediaError> {
        let unsupported = || MediaError::UnsupportedPlatform {
            kind,
            platform: format!("{os}-{arch}"),
        };
        let (url, asset, checksums_url, packaging) = match kind {
            SidecarKind::Ffmpeg => {
                // Static Linux / macOS LGPL builds are not zips (tar.xz) or do
                // not exist: use the system ffmpeg there (see `locate`).
                let target = match (os, arch) {
                    ("windows", "x86_64") => "win64",
                    ("windows", "aarch64") => "winarm64",
                    _ => return Err(unsupported()),
                };
                let base = format!("{GITHUB}/FFmpeg-Builds/FFmpeg-Builds/releases/download/latest");
                let asset = format!(
                    "ffmpeg-n{FFMPEG_BRANCH}-latest-{target}-lgpl-shared-{FFMPEG_BRANCH}.zip"
                );
                (
                    format!("{base}/{asset}"),
                    asset,
                    Some(format!("{base}/checksums.sha256")),
                    Packaging::Zip,
                )
            }
        };
        Ok(Self {
            kind,
            url,
            asset,
            checksums_url,
            sha256: None,
            packaging,
        })
    }

    /// Pins the expected SHA-256 of the asset.
    pub fn with_sha256(mut self, sha256: &str) -> Self {
        self.sha256 = Some(sha256.to_ascii_lowercase());
        self
    }
}

/// One installed sidecar, as recorded in `sidecars.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SidecarRecord {
    pub kind: SidecarKind,
    /// First line of `--version`.
    pub version: String,
    /// SHA-256 of the downloaded asset (zip or executable).
    pub sha256: String,
    pub source_url: String,
    /// Unix time (seconds).
    pub installed_at: u64,
    /// Files extracted into the sidecar directory.
    pub files: Vec<String>,
}

/// State of a sidecar for the UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SidecarStatus {
    pub kind: SidecarKind,
    /// Executable that will be used (managed copy or system `PATH`).
    pub path: Option<PathBuf>,
    /// Installed by the app (vs found on the system `PATH`).
    pub managed: bool,
    pub record: Option<SidecarRecord>,
    /// An official download exists for this platform.
    pub downloadable: bool,
}

/// Installs, locates and updates the sidecars in one directory.
#[derive(Debug, Clone)]
pub struct SidecarManager {
    dir: PathBuf,
    downloader: Downloader,
    sources: BTreeMap<SidecarKind, SidecarSource>,
    use_system_path: bool,
}

impl SidecarManager {
    /// Official sources for this platform, system `PATH` as fallback.
    pub fn new(dir: impl Into<PathBuf>, downloader: Downloader) -> Self {
        let sources = SidecarKind::ALL
            .iter()
            .filter_map(|k| SidecarSource::official(*k).ok().map(|s| (*k, s)))
            .collect();
        Self {
            dir: dir.into(),
            downloader,
            sources,
            use_system_path: true,
        }
    }

    /// Replaces the source of one sidecar (pinned version, mirror, tests).
    pub fn with_source(mut self, source: SidecarSource) -> Self {
        self.sources.insert(source.kind, source);
        self
    }

    /// Whether to fall back to programs found on the system `PATH`.
    pub fn with_system_path(mut self, enabled: bool) -> Self {
        self.use_system_path = enabled;
        self
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn source(&self, kind: SidecarKind) -> Option<&SidecarSource> {
        self.sources.get(&kind)
    }

    /// Path of the managed executable (whether it exists or not).
    pub fn managed_path(&self, kind: SidecarKind) -> PathBuf {
        self.dir.join(kind.name()).join(kind.exe_name())
    }

    /// Executable to use: the managed copy, else the system `PATH`.
    pub fn locate(&self, kind: SidecarKind) -> Option<PathBuf> {
        let managed = self.managed_path(kind);
        if managed.is_file() {
            return Some(managed);
        }
        if self.use_system_path {
            return find_in_path(&kind.exe_name());
        }
        None
    }

    pub fn status(&self, kind: SidecarKind) -> SidecarStatus {
        let managed_path = self.managed_path(kind);
        let managed = managed_path.is_file();
        SidecarStatus {
            kind,
            path: self.locate(kind),
            managed,
            record: managed
                .then(|| self.read_manifest().remove(&kind))
                .flatten(),
            downloadable: self.sources.contains_key(&kind),
        }
    }

    /// Downloads (or re-downloads, for an update) and installs a sidecar.
    /// The previous version stays in place until the new one has been
    /// verified and runs `--version`.
    pub fn install(
        &self,
        kind: SidecarKind,
        progress: &mut dyn FnMut(&Progress),
        cancel: &CancelToken,
    ) -> Result<SidecarRecord, MediaError> {
        let source = self
            .sources
            .get(&kind)
            .ok_or_else(|| MediaError::UnsupportedPlatform {
                kind,
                platform: format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH),
            })?;
        let sha256 = match (&source.sha256, &source.checksums_url) {
            (Some(pinned), _) => Some(pinned.clone()),
            (None, Some(url)) => {
                let text = self.downloader.fetch_text(url, CHECKSUM_FILE_LIMIT)?;
                Some(parse_checksum_file(&text, &source.asset).ok_or_else(|| {
                    MediaError::ChecksumUnavailable {
                        asset: source.asset.clone(),
                        url: url.clone(),
                    }
                })?)
            }
            (None, None) => None,
        };

        let downloads = self.dir.join(".downloads");
        let asset_path = downloads.join(&source.asset);
        let report = self.downloader.download_file(
            &source.url,
            &asset_path,
            &Expected { sha256, size: None },
            progress,
            cancel,
        )?;

        let staging = self.dir.join(format!("{}.new", kind.name()));
        remove_dir_if_exists(&staging)?;
        fs::create_dir_all(&staging).map_err(MediaError::io(&staging))?;
        let files = match source.packaging {
            Packaging::Executable => {
                let exe = staging.join(kind.exe_name());
                fs::copy(&asset_path, &exe).map_err(MediaError::io(&exe))?;
                vec![kind.exe_name()]
            }
            Packaging::Zip => extract_zip(&asset_path, &staging, kind)?,
        };
        let staged_exe = staging.join(kind.exe_name());
        if !staged_exe.is_file() {
            let _ = fs::remove_dir_all(&staging);
            return Err(MediaError::Archive {
                path: asset_path,
                message: format!("{} not found in the archive", kind.exe_name()),
            });
        }
        make_executable(&staged_exe)?;
        let version = match probe_version(kind, &staged_exe) {
            Ok(v) => v,
            Err(e) => {
                let _ = fs::remove_dir_all(&staging);
                return Err(e);
            }
        };

        let target = self.dir.join(kind.name());
        remove_dir_if_exists(&target)?;
        fs::rename(&staging, &target).map_err(MediaError::io(&target))?;
        let _ = fs::remove_file(&asset_path);

        let record = SidecarRecord {
            kind,
            version,
            sha256: report.sha256,
            source_url: source.url.clone(),
            installed_at: unix_now(),
            files,
        };
        let mut manifest = self.read_manifest();
        manifest.insert(kind, record.clone());
        self.write_manifest(&manifest)?;
        Ok(record)
    }

    /// Installs every missing sidecar that has an official download.
    pub fn install_missing(
        &self,
        progress: &mut dyn FnMut(SidecarKind, &Progress),
        cancel: &CancelToken,
    ) -> Result<Vec<SidecarRecord>, MediaError> {
        let mut done = Vec::new();
        for kind in SidecarKind::ALL {
            if self.managed_path(kind).is_file() || !self.sources.contains_key(&kind) {
                continue;
            }
            done.push(self.install(kind, &mut |p| progress(kind, p), cancel)?);
        }
        Ok(done)
    }

    /// Removes a managed sidecar.
    pub fn uninstall(&self, kind: SidecarKind) -> Result<(), MediaError> {
        remove_dir_if_exists(&self.dir.join(kind.name()))?;
        let mut manifest = self.read_manifest();
        if manifest.remove(&kind).is_some() {
            self.write_manifest(&manifest)?;
        }
        Ok(())
    }

    /// ffmpeg wrapper, if available.
    pub fn ffmpeg(&self) -> Result<Ffmpeg, MediaError> {
        self.locate(SidecarKind::Ffmpeg)
            .map(Ffmpeg::new)
            .ok_or(MediaError::SidecarMissing(SidecarKind::Ffmpeg))
    }

    fn read_manifest(&self) -> BTreeMap<SidecarKind, SidecarRecord> {
        fs::read_to_string(self.dir.join(SIDECAR_MANIFEST))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    fn write_manifest(&self, m: &BTreeMap<SidecarKind, SidecarRecord>) -> Result<(), MediaError> {
        let path = self.dir.join(SIDECAR_MANIFEST);
        let tmp = self.dir.join(format!("{SIDECAR_MANIFEST}.tmp"));
        let text = serde_json::to_string_pretty(m)
            .map_err(|e| MediaError::Parse(format!("sidecars manifest: {e}")))?;
        fs::write(&tmp, text).map_err(MediaError::io(&tmp))?;
        fs::rename(&tmp, &path).map_err(MediaError::io(&path))
    }
}

fn probe_version(kind: SidecarKind, exe: &Path) -> Result<String, MediaError> {
    first_line(&crate::process::capture(exe, kind.version_args())?)
}

/// Which archive entries a sidecar needs, flattened to their file name.
fn wanted_entry(kind: SidecarKind, path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?.to_owned();
    let in_bin = path
        .parent()
        .and_then(Path::file_name)
        .is_some_and(|p| p == "bin");
    let keep = match kind {
        // `bin/` holds ffmpeg, ffprobe and the LGPL shared libraries; ffplay
        // is not needed. LICENSE.txt must travel with the binaries (LGPL).
        SidecarKind::Ffmpeg => {
            (in_bin && !name.to_ascii_lowercase().starts_with("ffplay"))
                || name.eq_ignore_ascii_case("LICENSE.txt")
        }
    };
    keep.then_some(name)
}

/// Extracts the entries a sidecar needs into `dest` (flat), with path and
/// size checks. Returns the extracted file names.
pub(crate) fn extract_zip(
    archive: &Path,
    dest: &Path,
    kind: SidecarKind,
) -> Result<Vec<String>, MediaError> {
    let bad = |message: String| MediaError::Archive {
        path: archive.to_path_buf(),
        message,
    };
    let file = File::open(archive).map_err(MediaError::io(archive))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| bad(e.to_string()))?;
    let mut names = Vec::new();
    let mut total: u64 = 0;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|e| bad(e.to_string()))?;
        if entry.is_dir() {
            continue;
        }
        // `enclosed_name` rejects absolute paths and `..` (zip slip).
        let Some(path) = entry.enclosed_name() else {
            continue;
        };
        let Some(name) = wanted_entry(kind, &path) else {
            continue;
        };
        if names.contains(&name) {
            return Err(bad(format!("duplicate entry {name}")));
        }
        let out_path = dest.join(&name);
        let mut out = File::create(&out_path).map_err(MediaError::io(&out_path))?;
        let mut buf = vec![0u8; 256 * 1024];
        loop {
            let n = entry.read(&mut buf).map_err(|e| bad(e.to_string()))?;
            if n == 0 {
                break;
            }
            total += n as u64;
            if total > MAX_EXTRACTED_BYTES {
                return Err(bad("archive too large once extracted".into()));
            }
            out.write_all(&buf[..n])
                .map_err(MediaError::io(&out_path))?;
        }
        names.push(name);
    }
    names.sort();
    Ok(names)
}

fn remove_dir_if_exists(dir: &Path) -> Result<(), MediaError> {
    match fs::remove_dir_all(dir) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(MediaError::Io {
            path: dir.to_path_buf(),
            source: e,
        }),
    }
}

#[cfg(unix)]
fn make_executable(path: &Path) -> Result<(), MediaError> {
    use std::os::unix::fs::PermissionsExt;
    let mut perms = fs::metadata(path)
        .map_err(MediaError::io(path))?
        .permissions();
    perms.set_mode(0o755);
    fs::set_permissions(path, perms).map_err(MediaError::io(path))
}

#[cfg(not(unix))]
fn make_executable(_path: &Path) -> Result<(), MediaError> {
    Ok(())
}

/// Looks `exe` up in the system `PATH`.
pub fn find_in_path(exe: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(exe))
        .find(|candidate| candidate.is_file())
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn official_windows_source() {
        let f = SidecarSource::official_for(SidecarKind::Ffmpeg, "windows", "x86_64").unwrap();
        assert!(f.url.contains("-win64-lgpl-shared-"), "{}", f.url);
        assert!(!f.url.contains("-gpl"), "never the GPL variant");
        assert_eq!(f.packaging, Packaging::Zip);
        let policy = ta_models::download::HostPolicy::official();
        policy.check(&f.url).unwrap();
        policy.check(f.checksums_url.as_ref().unwrap()).unwrap();
        assert!(SidecarSource::official_for(SidecarKind::Ffmpeg, "linux", "x86_64").is_err());
    }

    #[test]
    fn archive_entry_selection() {
        let f = |p: &str| wanted_entry(SidecarKind::Ffmpeg, Path::new(p));
        assert_eq!(
            f("ffmpeg-n9.1-latest-win64-lgpl-shared-9.1/bin/ffmpeg.exe").as_deref(),
            Some("ffmpeg.exe")
        );
        assert_eq!(f("x/bin/avcodec-62.dll").as_deref(), Some("avcodec-62.dll"));
        assert_eq!(f("x/bin/ffplay.exe"), None);
        assert_eq!(f("x/LICENSE.txt").as_deref(), Some("LICENSE.txt"));
        assert_eq!(f("x/doc/ffmpeg.html"), None);
        assert_eq!(f("x/include/libavcodec/avcodec.h"), None);
    }
}
