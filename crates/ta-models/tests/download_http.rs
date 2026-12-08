//! Download tests against a local HTTP server (127.0.0.1): no Internet.

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use ta_models::download::testing::{FileServer, Route};
use ta_models::download::{
    CancelToken, DownloadError, Downloader, DownloaderConfig, Expected, HostPolicy, MODEL_MANIFEST,
    ModelState, ModelStore, Progress, part_path, sha256_bytes,
};
use ta_models::{Catalog, ModelEntry};

fn body(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i * 31 % 251) as u8).collect()
}

fn entry(
    id: &str,
    repo: Option<&str>,
    url: Option<&str>,
    files: &[(&str, &[u8], bool)],
) -> ModelEntry {
    let files: Vec<serde_json::Value> = files
        .iter()
        .map(|(path, bytes, with_sha)| {
            serde_json::json!({
                "path": path,
                "sha256": if *with_sha { Some(sha256_bytes(bytes)) } else { None },
                "size_bytes": bytes.len(),
            })
        })
        .collect();
    let pinned = repo.is_some();
    serde_json::from_value(serde_json::json!({
        "id": id, "name": id, "kind": "vad", "runtime": null, "languages": ["*"],
        "code_switching": null, "license": "MIT", "commercial_use": true,
        "attribution": "x", "gated": false, "redistributable": true,
        "license_verified": true,
        "source": { "hf_repo": repo, "url": url, "revision": if pinned { Some("abc123") } else { None }, "files": files },
        "pinned": false,
        "requirements": { "min_ram_gb": 1, "recommended_accel": ["cpu"] },
        "profiles": ["other"], "roles": ["vad"], "status": "candidate", "notes": ""
    }))
    .expect("test entry")
}

fn downloader(server: &FileServer) -> Downloader {
    Downloader::new(DownloaderConfig::local(server.base()).unwrap())
        .with_space_probe(Arc::new(|_: &Path| Some(u64::MAX)))
}

fn temp_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("ta-dl-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn downloads_a_pinned_model_from_hf_layout() {
    let server = FileServer::start();
    let a = body(700_000);
    let b = body(1234);
    server.route("/org/repo/resolve/abc123/model.bin", Route::file(a.clone()));
    server.route(
        "/org/repo/resolve/abc123/sub%20dir/conf.json",
        Route::file(b.clone()),
    );
    let e = entry(
        "test-model",
        Some("org/repo"),
        None,
        &[("model.bin", &a, true), ("sub dir/conf.json", &b, true)],
    );
    let dir = temp_dir("full");
    let mut last: Option<Progress> = None;
    let report = downloader(&server)
        .download_model(
            &e,
            &dir,
            &mut |p| last = Some(p.clone()),
            &CancelToken::new(),
        )
        .unwrap();
    assert_eq!(report.files.len(), 2);
    assert!(report.files.iter().all(|f| f.verified && !f.skipped));
    assert_eq!(fs::read(dir.join("test-model/model.bin")).unwrap(), a);
    assert_eq!(
        fs::read(dir.join("test-model/sub dir/conf.json")).unwrap(),
        b
    );
    assert!(dir.join("test-model").join(MODEL_MANIFEST).is_file());
    let last = last.unwrap();
    assert_eq!(last.downloaded, (a.len() + b.len()) as u64);
    assert_eq!(last.total, Some((a.len() + b.len()) as u64));
    assert_eq!(last.fraction(), Some(1.0));

    let store = ModelStore::new(&dir);
    assert_eq!(
        store.state(&e).unwrap(),
        ModelState::Present { verified: true }
    );
    assert_eq!(
        store.verify(&e, &CancelToken::new()).unwrap(),
        ModelState::Present { verified: true }
    );
    assert!(store.size_on_disk("test-model").unwrap() >= (a.len() + b.len()) as u64);

    // Second run: files are reused, nothing is requested again.
    let before = server.seen().len();
    let again = downloader(&server)
        .download_model(&e, &dir, &mut |_| {}, &CancelToken::new())
        .unwrap();
    assert!(again.files.iter().all(|f| f.skipped));
    assert_eq!(server.seen().len(), before);

    store.delete("test-model").unwrap();
    assert_eq!(store.state(&e).unwrap(), ModelState::Absent);
}

#[test]
fn resumes_after_a_cut_connection() {
    let server = FileServer::start();
    let data = body(600_000);
    server.route(
        "/f.bin",
        Route::File {
            body: data.clone(),
            cut_after: Some(200_000),
            cut_times: 1,
            ignore_range: false,
            throttle: None,
        },
    );
    let dir = temp_dir("resume");
    let dest = dir.join("f.bin");
    let expected = Expected {
        sha256: Some(sha256_bytes(&data)),
        size: Some(data.len() as u64),
    };
    let report = downloader(&server)
        .download_file(
            &server.url("/f.bin"),
            &dest,
            &expected,
            &mut |_| {},
            &CancelToken::new(),
        )
        .unwrap();
    assert_eq!(fs::read(&dest).unwrap(), data);
    assert!(report.verified);
    assert!(!part_path(&dest).exists());
    let seen = server.seen();
    assert_eq!(seen.len(), 2, "{seen:?}");
    let resumed_at = seen[1].range.as_deref().unwrap();
    assert!(resumed_at.starts_with("bytes=") && resumed_at != "bytes=0-");
}

#[test]
fn resumes_from_an_existing_part_file_across_runs() {
    let server = FileServer::start();
    let data = body(300_000);
    server.route(
        "/org/r/resolve/abc123/w.bin",
        Route::File {
            body: data.clone(),
            cut_after: Some(100_000),
            cut_times: 1,
            ignore_range: false,
            throttle: None,
        },
    );
    let e = entry(
        "resume-model",
        Some("org/r"),
        None,
        &[("w.bin", &data, true)],
    );
    let dir = temp_dir("resume-runs");
    let mut config = DownloaderConfig::local(server.base()).unwrap();
    config.retries = 0;
    let no_retry = Downloader::new(config);
    let err = no_retry
        .download_model(&e, &dir, &mut |_| {}, &CancelToken::new())
        .unwrap_err();
    assert!(matches!(err, DownloadError::Transport { .. }), "{err}");
    let store = ModelStore::new(&dir);
    assert!(
        matches!(store.state(&e).unwrap(), ModelState::Partial { downloaded_bytes, .. } if downloaded_bytes > 0)
    );

    let report = downloader(&server)
        .download_model(&e, &dir, &mut |_| {}, &CancelToken::new())
        .unwrap();
    assert!(report.files[0].resumed_from > 0);
    assert_eq!(fs::read(dir.join("resume-model/w.bin")).unwrap(), data);
}

#[test]
fn server_ignoring_range_restarts_cleanly() {
    let server = FileServer::start();
    let data = body(400_000);
    server.route(
        "/f.bin",
        Route::File {
            body: data.clone(),
            cut_after: Some(150_000),
            cut_times: 1,
            ignore_range: true,
            throttle: None,
        },
    );
    let dir = temp_dir("norange");
    let dest = dir.join("f.bin");
    let expected = Expected {
        sha256: Some(sha256_bytes(&data)),
        size: None,
    };
    downloader(&server)
        .download_file(
            &server.url("/f.bin"),
            &dest,
            &expected,
            &mut |_| {},
            &CancelToken::new(),
        )
        .unwrap();
    assert_eq!(fs::read(&dest).unwrap(), data);
}

#[test]
fn wrong_checksum_fails_and_removes_the_file() {
    let server = FileServer::start();
    server.route("/f.bin", Route::file(body(50_000)));
    let dir = temp_dir("badsha");
    let dest = dir.join("f.bin");
    let expected = Expected {
        sha256: Some("0".repeat(64)),
        size: None,
    };
    let err = downloader(&server)
        .download_file(
            &server.url("/f.bin"),
            &dest,
            &expected,
            &mut |_| {},
            &CancelToken::new(),
        )
        .unwrap_err();
    assert!(
        matches!(err, DownloadError::ChecksumMismatch { .. }),
        "{err}"
    );
    assert!(!dest.exists());
    assert!(!part_path(&dest).exists());
}

#[test]
fn wrong_size_is_rejected_before_writing() {
    let server = FileServer::start();
    server.route("/f.bin", Route::file(body(1000)));
    let dir = temp_dir("badsize");
    let dest = dir.join("f.bin");
    let expected = Expected {
        sha256: None,
        size: Some(999),
    };
    let err = downloader(&server)
        .download_file(
            &server.url("/f.bin"),
            &dest,
            &expected,
            &mut |_| {},
            &CancelToken::new(),
        )
        .unwrap_err();
    assert!(matches!(err, DownloadError::SizeMismatch { .. }), "{err}");
    assert!(!dest.exists());
}

#[test]
fn cancellation_keeps_the_part_file_for_resume() {
    let server = FileServer::start();
    let data = body(2_000_000);
    server.route(
        "/big.bin",
        Route::File {
            body: data.clone(),
            cut_after: None,
            cut_times: 0,
            ignore_range: false,
            throttle: Some(Duration::from_millis(2)),
        },
    );
    let dir = temp_dir("cancel");
    let dest = dir.join("big.bin");
    let expected = Expected {
        sha256: Some(sha256_bytes(&data)),
        size: Some(data.len() as u64),
    };
    let cancel = CancelToken::new();
    let c = cancel.clone();
    let err = downloader(&server)
        .download_file(
            &server.url("/big.bin"),
            &dest,
            &expected,
            &mut |p| {
                if p.file_downloaded > 0 {
                    c.cancel();
                }
            },
            &cancel,
        )
        .unwrap_err();
    assert!(matches!(err, DownloadError::Cancelled), "{err}");
    assert!(!dest.exists());
    let partial = fs::metadata(part_path(&dest)).unwrap().len();
    assert!(partial > 0 && partial < data.len() as u64);

    let report = downloader(&server)
        .download_file(
            &server.url("/big.bin"),
            &dest,
            &expected,
            &mut |_| {},
            &CancelToken::new(),
        )
        .unwrap();
    assert_eq!(report.resumed_from, partial);
    assert_eq!(fs::read(&dest).unwrap(), data);
}

#[test]
fn disallowed_hosts_are_refused_without_any_request() {
    let server = FileServer::start();
    let dl = downloader(&server);
    let dir = temp_dir("hosts");
    for url in [
        "https://example.com/x.bin",
        "https://huggingface.co/org/repo/resolve/main/x.bin",
    ] {
        let err = dl
            .download_file(
                url,
                &dir.join("x"),
                &Expected::default(),
                &mut |_| {},
                &CancelToken::new(),
            )
            .unwrap_err();
        assert!(matches!(err, DownloadError::HostNotAllowed { .. }), "{err}");
    }
    // A redirect towards a host outside the policy is refused too.
    server.route("/redir", Route::Redirect("http://example.com/evil".into()));
    let err = dl
        .download_file(
            &server.url("/redir"),
            &dir.join("y"),
            &Expected::default(),
            &mut |_| {},
            &CancelToken::new(),
        )
        .unwrap_err();
    assert!(matches!(err, DownloadError::HostNotAllowed { .. }), "{err}");
    assert_eq!(server.seen().len(), 1);
}

#[test]
fn redirects_are_followed_and_token_stays_on_the_hf_host() {
    let hf = FileServer::start();
    let cdn = FileServer::start();
    let data = body(10_000);
    cdn.route("/blob", Route::file(data.clone()));
    hf.route(
        "/org/m/resolve/abc123/w.bin",
        Route::Redirect(cdn.url("/blob")),
    );
    let mut config = DownloaderConfig::local(hf.base()).unwrap();
    config.policy = config.policy.allow_origin(cdn.base()).unwrap();
    config.hf_token = Some("secret".into());
    let dl = Downloader::new(config).with_space_probe(Arc::new(|_: &Path| None));
    let e = entry(
        "redir-model",
        Some("org/m"),
        None,
        &[("w.bin", &data, true)],
    );
    let dir = temp_dir("redirect");
    dl.download_model(&e, &dir, &mut |_| {}, &CancelToken::new())
        .unwrap();
    assert_eq!(fs::read(dir.join("redir-model/w.bin")).unwrap(), data);
    assert_eq!(hf.seen()[0].authorization.as_deref(), Some("Bearer secret"));
    assert_eq!(cdn.seen()[0].authorization, None);
}

#[test]
fn http_errors_retry_only_when_transient() {
    let server = FileServer::start();
    server.route("/gone", Route::Status(404));
    server.route("/busy", Route::Status(503));
    let dl = downloader(&server);
    let dir = temp_dir("status");
    let err = dl
        .download_file(
            &server.url("/gone"),
            &dir.join("a"),
            &Expected::default(),
            &mut |_| {},
            &CancelToken::new(),
        )
        .unwrap_err();
    assert!(
        matches!(err, DownloadError::Http { status: 404, .. }),
        "{err}"
    );
    assert_eq!(server.seen().len(), 1);
    let err = dl
        .download_file(
            &server.url("/busy"),
            &dir.join("b"),
            &Expected::default(),
            &mut |_| {},
            &CancelToken::new(),
        )
        .unwrap_err();
    assert!(
        matches!(err, DownloadError::Http { status: 503, .. }),
        "{err}"
    );
    // First attempt + 3 retries (DownloaderConfig::local).
    assert_eq!(server.seen().len(), 1 + 4);
}

#[test]
fn insufficient_disk_space_is_detected_before_downloading() {
    let server = FileServer::start();
    let data = body(5000);
    server.route("/u/w.bin", Route::file(data.clone()));
    let e = entry(
        "space-model",
        None,
        Some(&server.url("/u")),
        &[("w.bin", &data, false)],
    );
    let dl = Downloader::new(DownloaderConfig::local(server.base()).unwrap())
        .with_space_probe(Arc::new(|_: &Path| Some(1000)));
    let dir = temp_dir("space");
    let err = dl
        .download_model(&e, &dir, &mut |_| {}, &CancelToken::new())
        .unwrap_err();
    assert!(
        matches!(err, DownloadError::InsufficientSpace { .. }),
        "{err}"
    );
    assert!(server.seen().is_empty());
}

#[test]
fn plain_url_source_without_checksum() {
    let server = FileServer::start();
    let data = body(4096);
    server.route("/rel/v1/w.bin", Route::file(data.clone()));
    let e = entry(
        "url-model",
        None,
        Some(&server.url("/rel/v1/")),
        &[("w.bin", &data, false)],
    );
    let dir = temp_dir("url");
    let report = downloader(&server)
        .download_model(&e, &dir, &mut |_| {}, &CancelToken::new())
        .unwrap();
    assert!(report.unpinned);
    assert!(!report.files[0].verified);
    assert_eq!(report.files[0].sha256, sha256_bytes(&data));
    assert_eq!(
        ModelStore::new(&dir).state(&e).unwrap(),
        ModelState::Present { verified: false }
    );
}

#[test]
fn fetch_text_reads_small_files_with_a_limit() {
    let server = FileServer::start();
    server.route("/sums", Route::file(b"abc  file\n".to_vec()));
    server.route("/huge", Route::file(body(10_000)));
    let dl = downloader(&server);
    assert_eq!(
        dl.fetch_text(&server.url("/sums"), 1024).unwrap(),
        "abc  file\n"
    );
    assert!(matches!(
        dl.fetch_text(&server.url("/huge"), 1024),
        Err(DownloadError::TooLarge { .. })
    ));
}

#[test]
fn store_states_and_orphan_cleanup() {
    let dir = temp_dir("store");
    let a = body(100);
    let e = entry(
        "store-model",
        Some("org/s"),
        None,
        &[("w.bin", &a, true), ("x.bin", &a, true)],
    );
    let catalog = Catalog {
        schema: None,
        version: 1,
        models: vec![e.clone()],
    };
    let store = ModelStore::new(&dir);
    assert_eq!(store.state(&e).unwrap(), ModelState::Absent);

    let mdir = dir.join("store-model");
    fs::create_dir_all(&mdir).unwrap();
    fs::write(mdir.join("w.bin.part"), &a[..10]).unwrap();
    fs::write(mdir.join("old-revision.bin.part"), b"x").unwrap();
    fs::write(mdir.join("blob.incomplete"), b"x").unwrap();
    fs::create_dir_all(dir.join("unknown-model")).unwrap();
    fs::write(dir.join("unknown-model/y.part"), b"x").unwrap();
    assert!(matches!(
        store.state(&e).unwrap(),
        ModelState::Partial {
            downloaded_bytes: 10,
            expected_bytes: Some(200)
        }
    ));
    let mut removed = store.clean_orphans(&catalog).unwrap();
    removed.sort();
    assert_eq!(removed.len(), 3, "{removed:?}");
    assert!(
        mdir.join("w.bin.part").exists(),
        "resumable part must be kept"
    );

    // Wrong size on disk = corrupt.
    fs::write(mdir.join("w.bin"), &a).unwrap();
    fs::write(mdir.join("x.bin"), &a[..50]).unwrap();
    assert!(matches!(
        store.state(&e).unwrap(),
        ModelState::Corrupt { .. }
    ));
    // Right size, wrong bytes: only `verify` (rehash) sees it.
    fs::write(mdir.join("x.bin"), vec![0u8; 100]).unwrap();
    assert_eq!(
        store.state(&e).unwrap(),
        ModelState::Present { verified: false }
    );
    assert!(matches!(
        store.verify(&e, &CancelToken::new()).unwrap(),
        ModelState::Corrupt { .. }
    ));
    assert!(store.model_dir("../etc").is_err());
}

#[test]
fn official_policy_refuses_the_local_server() {
    let server = FileServer::start();
    server.route("/f", Route::file(body(10)));
    let mut config = DownloaderConfig::local(server.base()).unwrap();
    config.policy = HostPolicy::official();
    let err = Downloader::new(config)
        .download_file(
            &server.url("/f"),
            &temp_dir("official").join("f"),
            &Expected::default(),
            &mut |_| {},
            &CancelToken::new(),
        )
        .unwrap_err();
    assert!(matches!(err, DownloadError::HostNotAllowed { .. }));
    assert!(server.seen().is_empty());
}
