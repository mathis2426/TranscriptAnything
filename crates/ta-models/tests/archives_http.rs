//! Archive models (sherpa-onnx `.tar.bz2` layout): download from a local HTTP
//! server (127.0.0.1, no Internet), extraction, manifest, store states.

use std::fs;
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ta_models::ModelEntry;
use ta_models::download::testing::{FileServer, Route};
use ta_models::download::{
    CancelToken, DownloadError, Downloader, DownloaderConfig, EXTRACT_STAGING_PREFIX,
    MODEL_MANIFEST, ModelManifest, ModelState, ModelStore, Progress, ProgressPhase, sha256_bytes,
};

fn body(len: usize, seed: usize) -> Vec<u8> {
    (0..len).map(|i| ((i * 31 + seed) % 251) as u8).collect()
}

/// Catalog entry with one archive served at `/<archive>`.
fn entry(id: &str, base: &str, archive: &str, bytes: &[u8], pinned: bool) -> ModelEntry {
    serde_json::from_value(serde_json::json!({
        "id": id, "name": id, "kind": "asr_batch", "runtime": "sherpa_onnx", "languages": ["*"],
        "code_switching": null, "license": "MIT", "commercial_use": true,
        "attribution": "x", "gated": false, "redistributable": true,
        "license_verified": true,
        "source": {
            "hf_repo": null, "url": base, "revision": null,
            "files": [{
                "path": archive,
                "sha256": if pinned { Some(sha256_bytes(bytes)) } else { None },
                "size_bytes": if pinned { Some(bytes.len()) } else { None },
            }]
        },
        "pinned": pinned,
        "requirements": { "min_ram_gb": 1, "recommended_accel": ["cpu"], "est_size_mb": 1 },
        "profiles": ["other"], "roles": ["batch"], "status": "candidate", "notes": ""
    }))
    .expect("test entry")
}

fn downloader(server: &FileServer) -> Downloader {
    Downloader::new(DownloaderConfig::local(server.base()).unwrap())
        .with_space_probe(Arc::new(|_: &Path| Some(u64::MAX)))
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ta-arc-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn tar(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut builder = tar::Builder::new(Vec::new());
    for (path, data) in files {
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        builder.append_data(&mut header, path, *data).unwrap();
    }
    builder.into_inner().unwrap()
}

/// Tar with raw entry names (bypasses the checks of `tar::Builder`).
fn raw_tar(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut builder = tar::Builder::new(Vec::new());
    for (name, data) in files {
        let mut header = tar::Header::new_old();
        header.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
        header.set_entry_type(tar::EntryType::Regular);
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        builder.append(&header, *data).unwrap();
    }
    builder.into_inner().unwrap()
}

fn bz2(data: &[u8]) -> Vec<u8> {
    let mut enc = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::fast());
    enc.write_all(data).unwrap();
    enc.finish().unwrap()
}

fn gz(data: &[u8]) -> Vec<u8> {
    let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    enc.write_all(data).unwrap();
    enc.finish().unwrap()
}

fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for (name, data) in files {
        writer.start_file(*name, options).unwrap();
        writer.write_all(data).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn manifest(dir: &Path) -> ModelManifest {
    serde_json::from_str(&fs::read_to_string(dir.join(MODEL_MANIFEST)).unwrap()).unwrap()
}

fn no_staging(dir: &Path) -> bool {
    fs::read_dir(dir).unwrap().flatten().all(|e| {
        !e.file_name()
            .to_string_lossy()
            .starts_with(EXTRACT_STAGING_PREFIX)
    })
}

#[test]
fn sherpa_tar_bz2_is_extracted_recorded_and_deleted() {
    let server = FileServer::start();
    let encoder = body(700_000, 1);
    let tokens = b"<blk> 0\na 1\n".to_vec();
    let wav = body(5_000, 2);
    let name = "sherpa-onnx-test-int8.tar.bz2";
    let archive = bz2(&tar(&[
        ("sherpa-onnx-test-int8/encoder.int8.onnx", &encoder),
        ("sherpa-onnx-test-int8/tokens.txt", &tokens),
        ("sherpa-onnx-test-int8/test_wavs/0.wav", &wav),
    ]));
    server.route(&format!("/{name}"), Route::file(archive.clone()));
    let e = entry("sherpa-test", server.base(), name, &archive, true);
    let root = temp_dir("sherpa");
    let dir = root.join("sherpa-test");

    let mut events: Vec<Progress> = Vec::new();
    let report = downloader(&server)
        .download_model(
            &e,
            &root,
            &mut |p| events.push(p.clone()),
            &CancelToken::new(),
        )
        .unwrap();
    assert_eq!(report.files.len(), 1);
    assert!(report.files[0].verified);

    // Single top-level folder unwrapped: files directly in the model dir.
    assert_eq!(fs::read(dir.join("encoder.int8.onnx")).unwrap(), encoder);
    assert_eq!(fs::read(dir.join("tokens.txt")).unwrap(), tokens);
    assert_eq!(fs::read(dir.join("test_wavs/0.wav")).unwrap(), wav);
    assert!(!dir.join(name).exists(), "archive deleted");
    assert!(!dir.join("sherpa-onnx-test-int8").exists());
    assert!(no_staging(&dir));

    let m = manifest(&dir);
    assert_eq!(m.files[0].path, name);
    assert_eq!(m.files[0].sha256, sha256_bytes(&archive));
    let rec = m.archive(name).unwrap();
    assert_eq!(rec.size, archive.len() as u64);
    assert_eq!(rec.sha256, sha256_bytes(&archive));
    let paths: Vec<&str> = rec.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(
        paths,
        ["encoder.int8.onnx", "test_wavs/0.wav", "tokens.txt"]
    );
    assert_eq!(rec.files[0].sha256, sha256_bytes(&encoder));
    let total = (encoder.len() + tokens.len() + wav.len()) as u64;
    assert_eq!(rec.extracted_bytes, total);

    // Progress: download, then extraction ending on the whole content.
    assert_eq!(events[0].phase, ProgressPhase::Download);
    let last = events.last().unwrap();
    assert_eq!(last.phase, ProgressPhase::Extract);
    assert_eq!(last.extracted_bytes, total);
    assert_eq!(last.file_downloaded, archive.len() as u64);
    assert_eq!(last.file_total, Some(archive.len() as u64));
    let json = serde_json::to_value(last).unwrap();
    assert_eq!(json["phase"], "extract");
    assert!(json.get("downloaded").is_some() && json.get("bytes_per_sec").is_some());

    let store = ModelStore::new(&root);
    assert_eq!(
        store.state(&e).unwrap(),
        ModelState::Present { verified: true }
    );
    assert_eq!(
        store.verify(&e, &CancelToken::new()).unwrap(),
        ModelState::Present { verified: true }
    );
    assert!(store.size_on_disk("sherpa-test").unwrap() >= total);

    // Second run: intact extraction reused, nothing requested.
    let before = server.seen().len();
    let again = downloader(&server)
        .download_model(&e, &root, &mut |_| {}, &CancelToken::new())
        .unwrap();
    assert!(again.files[0].skipped);
    assert_eq!(server.seen().len(), before);

    // Same size, other bytes: only `verify` notices.
    fs::write(dir.join("tokens.txt"), vec![b'x'; tokens.len()]).unwrap();
    assert_eq!(
        store.state(&e).unwrap(),
        ModelState::Present { verified: true }
    );
    assert!(matches!(
        store.verify(&e, &CancelToken::new()).unwrap(),
        ModelState::Corrupt { .. }
    ));

    // Missing extracted file: corrupt; a new download repairs it.
    fs::remove_file(dir.join("test_wavs/0.wav")).unwrap();
    let ModelState::Corrupt { reason } = store.state(&e).unwrap() else {
        panic!("expected corrupt");
    };
    assert!(reason.contains("test_wavs/0.wav"), "{reason}");
    downloader(&server)
        .download_model(&e, &root, &mut |_| {}, &CancelToken::new())
        .unwrap();
    assert_eq!(server.seen().len(), before + 1);
    assert_eq!(fs::read(dir.join("tokens.txt")).unwrap(), tokens);
    assert_eq!(
        store.verify(&e, &CancelToken::new()).unwrap(),
        ModelState::Present { verified: true }
    );

    store.delete("sherpa-test").unwrap();
    assert_eq!(store.state(&e).unwrap(), ModelState::Absent);
}

#[test]
fn tar_gz_and_zip_archives_with_several_roots() {
    let server = FileServer::start();
    let a = body(50_000, 3);
    let b = body(1_000, 4);
    let cases = [
        (
            "multi-tgz",
            "model.tgz",
            gz(&tar(&[("a.onnx", &a), ("tok/b.json", &b)])),
        ),
        (
            "multi-zip",
            "model.zip",
            zip(&[("a.onnx", &a), ("tok/b.json", &b)]),
        ),
        (
            "single-zip",
            "pkg.zip",
            zip(&[("pkg/a.onnx", &a), ("pkg/tok/b.json", &b)]),
        ),
    ];
    let root = temp_dir("formats");
    let store = ModelStore::new(&root);
    for (id, name, archive) in &cases {
        server.route(&format!("/{name}"), Route::file(archive.clone()));
        // Unpinned (no checksum in the catalog), like the sherpa entries today.
        let e = entry(id, server.base(), name, archive, false);
        downloader(&server)
            .download_model(&e, &root, &mut |_| {}, &CancelToken::new())
            .unwrap();
        let dir = root.join(id);
        assert_eq!(fs::read(dir.join("a.onnx")).unwrap(), a, "{id}");
        assert_eq!(fs::read(dir.join("tok/b.json")).unwrap(), b, "{id}");
        assert!(!dir.join(name).exists(), "{id}");
        assert_eq!(
            store.state(&e).unwrap(),
            ModelState::Present { verified: false },
            "{id}"
        );
        assert_eq!(
            store.verify(&e, &CancelToken::new()).unwrap(),
            ModelState::Present { verified: false },
            "{id}"
        );
    }
}

#[test]
fn malicious_archives_write_nothing_outside() {
    let server = FileServer::start();
    let root = temp_dir("evil");
    let cases = [
        (
            "evil-tar",
            "evil.tar.bz2",
            bz2(&raw_tar(&[("ok.txt", b"ok"), ("../evil", b"pwned")])),
        ),
        (
            "evil-abs",
            "abs.tar.gz",
            gz(&raw_tar(&[("/tmp/ta-evil-abs", b"pwned")])),
        ),
        (
            "evil-zip",
            "evil.zip",
            zip(&[("ok.txt", b"ok"), ("../evil", b"pwned")]),
        ),
        (
            "evil-manifest",
            "m.tar.gz",
            gz(&raw_tar(&[(MODEL_MANIFEST, b"{}")])),
        ),
    ];
    let store = ModelStore::new(&root);
    for (id, name, archive) in &cases {
        server.route(&format!("/{name}"), Route::file(archive.clone()));
        let e = entry(id, server.base(), name, archive, true);
        let err = downloader(&server)
            .download_model(&e, &root, &mut |_| {}, &CancelToken::new())
            .unwrap_err();
        assert!(
            matches!(&err, DownloadError::Io { source, .. } if source.kind() == std::io::ErrorKind::InvalidData),
            "{id}: {err}"
        );
        let dir = root.join(id);
        assert!(!root.join("evil").exists(), "{id}");
        assert!(!dir.join("ok.txt").exists(), "{id}: nothing half-extracted");
        assert!(no_staging(&dir), "{id}");
        assert!(!dir.join(MODEL_MANIFEST).exists(), "{id}");
        // The checked archive stays: the model reads as partial, not present.
        assert!(dir.join(name).is_file(), "{id}");
        assert!(
            matches!(store.state(&e).unwrap(), ModelState::Partial { .. }),
            "{id}"
        );
    }
    assert!(!Path::new("/tmp/ta-evil-abs").exists());
}

#[test]
fn cancelling_the_extraction_keeps_the_archive() {
    let server = FileServer::start();
    let big = body(3_000_000, 5);
    let name = "big.tar.gz";
    let archive = gz(&tar(&[
        ("pkg/big.onnx", &big),
        ("pkg/tokens.txt", b"a 0\n"),
    ]));
    server.route(&format!("/{name}"), Route::file(archive.clone()));
    let e = entry("cancel-extract", server.base(), name, &archive, true);
    let root = temp_dir("cancel-extract");
    let dir = root.join("cancel-extract");

    let cancel = CancelToken::new();
    let c = cancel.clone();
    let err = downloader(&server)
        .download_model(
            &e,
            &root,
            &mut |p| {
                // The extraction-start event is always emitted (progress is
                // throttled afterwards); mid-file cancellation is covered by
                // the unit tests of `extract`.
                if p.phase == ProgressPhase::Extract {
                    c.cancel();
                }
            },
            &cancel,
        )
        .unwrap_err();
    assert!(matches!(err, DownloadError::Cancelled), "{err}");
    assert!(dir.join(name).is_file(), "archive kept");
    assert!(!dir.join("big.onnx").exists());
    assert!(no_staging(&dir));
    let store = ModelStore::new(&root);
    assert!(matches!(
        store.state(&e).unwrap(),
        ModelState::Partial { .. }
    ));

    // Retry: no new request, only the extraction.
    let before = server.seen().len();
    let report = downloader(&server)
        .download_model(&e, &root, &mut |_| {}, &CancelToken::new())
        .unwrap();
    assert_eq!(server.seen().len(), before);
    assert!(report.files[0].skipped);
    assert_eq!(fs::read(dir.join("big.onnx")).unwrap(), big);
    assert!(!dir.join(name).exists());
    assert_eq!(
        store.state(&e).unwrap(),
        ModelState::Present { verified: true }
    );
}
