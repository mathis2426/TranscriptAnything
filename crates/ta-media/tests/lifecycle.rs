//! Sidecar lifecycle with a fake ffmpeg (`ta-fake-sidecar`) served by a local
//! HTTP server (127.0.0.1): no Internet, no real sidecar.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ta_media::sidecar::find_in_path;
use ta_media::{
    CancelToken, Ffmpeg, MediaError, Packaging, PrepareEvent, SidecarKind, SidecarManager,
    SidecarSource, missing_sidecars, prepare_audio,
};
use ta_models::download::testing::{FileServer, Route};
use ta_models::download::{DownloadError, Downloader, DownloaderConfig, sha256_bytes};

const EXE: &str = std::env::consts::EXE_SUFFIX;

fn fake_bytes() -> Vec<u8> {
    fs::read(env!("CARGO_BIN_EXE_ta-fake-sidecar")).unwrap()
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ta-media-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Copies the fake sidecar as `<dir>/<name><EXE>`.
fn fake_as(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(format!("{name}{EXE}"));
    fs::copy(env!("CARGO_BIN_EXE_ta-fake-sidecar"), &path).unwrap();
    path
}

fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, bytes) in entries {
        w.start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        w.write_all(bytes).unwrap();
    }
    w.finish().unwrap().into_inner()
}

fn downloader(server: &FileServer) -> Downloader {
    Downloader::new(DownloaderConfig::local(server.base()).unwrap())
        .with_space_probe(Arc::new(|_: &Path| None))
}

/// Serves ffmpeg like its GitHub release does; `sums` overrides the checksum file.
fn serve_ffmpeg(server: &FileServer, sums: Option<String>) -> Vec<SidecarSource> {
    let fake = fake_bytes();
    let ff_zip = zip_of(&[
        (
            &format!("ffmpeg-n9.1-latest-win64-lgpl-shared-9.1/bin/ffmpeg{EXE}"),
            &fake,
        ),
        (
            &format!("ffmpeg-n9.1-latest-win64-lgpl-shared-9.1/bin/ffplay{EXE}"),
            b"x",
        ),
        (
            "ffmpeg-n9.1-latest-win64-lgpl-shared-9.1/bin/avcodec-62.dll",
            b"dll",
        ),
        (
            "ffmpeg-n9.1-latest-win64-lgpl-shared-9.1/LICENSE.txt",
            b"LGPL v2.1",
        ),
        (
            "ffmpeg-n9.1-latest-win64-lgpl-shared-9.1/doc/ffmpeg.html",
            b"<html>",
        ),
    ]);
    let sums = sums.unwrap_or_else(|| format!("{}  ffmpeg.zip\n", sha256_bytes(&ff_zip)));
    server.route("/ff/checksums.sha256", Route::file(sums.into_bytes()));
    server.route("/ff/ffmpeg.zip", Route::file(ff_zip));
    vec![SidecarSource {
        kind: SidecarKind::Ffmpeg,
        url: server.url("/ff/ffmpeg.zip"),
        asset: "ffmpeg.zip".into(),
        checksums_url: Some(server.url("/ff/checksums.sha256")),
        sha256: None,
        packaging: Packaging::Zip,
    }]
}

fn manager(server: &FileServer, dir: &Path, sources: Vec<SidecarSource>) -> SidecarManager {
    sources.into_iter().fold(
        SidecarManager::new(dir, downloader(server)).with_system_path(false),
        SidecarManager::with_source,
    )
}

#[test]
fn installs_and_removes_ffmpeg() {
    let server = FileServer::start();
    let dir = temp_dir("install");
    let m = manager(&server, &dir, serve_ffmpeg(&server, None));
    assert!(m.locate(SidecarKind::Ffmpeg).is_none());
    let mut events = 0;
    let records = m
        .install_missing(&mut |_, _| events += 1, &CancelToken::new())
        .unwrap();
    assert_eq!(records.len(), 1);
    assert!(events >= 1);

    let ff = m.status(SidecarKind::Ffmpeg).record.unwrap();
    assert!(ff.version.starts_with("ffmpeg version 9.1-fake"));
    assert_eq!(
        ff.files,
        vec![
            "LICENSE.txt".to_string(),
            "avcodec-62.dll".into(),
            format!("ffmpeg{EXE}")
        ]
    );
    assert!(!dir.join(format!("ffmpeg/ffplay{EXE}")).exists());
    assert!(dir.join("ffmpeg/LICENSE.txt").is_file());
    assert!(!dir.join(".downloads/ffmpeg.zip").exists());
    assert!(m.ffmpeg().is_ok());

    // Nothing left to install.
    assert!(
        m.install_missing(&mut |_, _| {}, &CancelToken::new())
            .unwrap()
            .is_empty()
    );
    m.uninstall(SidecarKind::Ffmpeg).unwrap();
    assert!(m.locate(SidecarKind::Ffmpeg).is_none());
    assert!(m.status(SidecarKind::Ffmpeg).record.is_none());
}

#[test]
fn bad_or_missing_checksum_installs_nothing() {
    let server = FileServer::start();
    let wrong = format!("{}  ffmpeg.zip\n", "0".repeat(64));
    let dir = temp_dir("badsum");
    let m = manager(&server, &dir, serve_ffmpeg(&server, Some(wrong)));
    let err = m
        .install(SidecarKind::Ffmpeg, &mut |_| {}, &CancelToken::new())
        .unwrap_err();
    assert!(
        matches!(
            err,
            MediaError::Download(DownloadError::ChecksumMismatch { .. })
        ),
        "{err}"
    );
    assert!(m.locate(SidecarKind::Ffmpeg).is_none());
    assert!(!dir.join("ffmpeg.new").exists());

    let server = FileServer::start();
    let sources = serve_ffmpeg(
        &server,
        Some(format!(
            "{}  other.zip\n{}  x\n",
            "1".repeat(64),
            "2".repeat(64)
        )),
    );
    let m = manager(&server, &temp_dir("nosum"), sources);
    let err = m
        .install(SidecarKind::Ffmpeg, &mut |_| {}, &CancelToken::new())
        .unwrap_err();
    assert!(
        matches!(err, MediaError::ChecksumUnavailable { .. }),
        "{err}"
    );
}

#[test]
fn extracts_wav_with_progress() {
    let dir = temp_dir("extract");
    let ffmpeg = Ffmpeg::new(fake_as(&dir, "ffmpeg"));
    assert!(ffmpeg.version().unwrap().contains("9.1-fake"));
    let input = dir.join("réunion d'équipe.mp4");
    fs::write(&input, b"not really a video").unwrap();
    let out = dir.join("out/talk.wav");
    let mut fractions = Vec::new();
    let audio = ffmpeg
        .extract_wav16k(
            &input,
            &out,
            None,
            &mut |p| fractions.push(p.fraction()),
            &CancelToken::new(),
        )
        .unwrap();
    assert_eq!(audio.duration_s, Some(2.0));
    assert_eq!(fractions.len(), 4);
    // stderr (Duration) and stdout (progress) are separate pipes: an early
    // block may arrive before the duration is known.
    let known: Vec<f64> = fractions.iter().flatten().copied().collect();
    assert!(known.len() >= 2, "{fractions:?}");
    assert!(known.windows(2).all(|w| w[0] <= w[1]));
    assert_eq!(fractions.last(), Some(&Some(1.0)));
    let wav = fs::read(&out).unwrap();
    assert_eq!(&wav[..4], b"RIFF");
    assert_eq!(u32::from_le_bytes(wav[24..28].try_into().unwrap()), 16_000);
    assert!(!dir.join("out/talk.wav.part").exists());
}

#[test]
fn extraction_can_be_cancelled() {
    let dir = temp_dir("cancel");
    let ffmpeg = Ffmpeg::new(fake_as(&dir, "ffmpeg"));
    let input = dir.join("hang.mp4");
    fs::write(&input, b"x").unwrap();
    let out = dir.join("hang.wav");
    let cancel = CancelToken::new();
    let c = cancel.clone();
    let mut seen = 0;
    let started = std::time::Instant::now();
    let err = ffmpeg
        .extract_wav16k(
            &input,
            &out,
            None,
            &mut |_| {
                seen += 1;
                if seen == 3 {
                    c.cancel();
                }
            },
            &cancel,
        )
        .unwrap_err();
    assert!(matches!(err, MediaError::Cancelled), "{err}");
    assert!(started.elapsed() < std::time::Duration::from_secs(10));
    assert!(!out.exists());
    assert!(!dir.join("hang.wav.part").exists());
}

#[test]
fn extraction_errors_are_reported() {
    let dir = temp_dir("errors");
    let ffmpeg = Ffmpeg::new(fake_as(&dir, "ffmpeg"));
    let err = ffmpeg
        .extract_wav16k(
            &dir.join("missing.mp4"),
            &dir.join("o.wav"),
            None,
            &mut |_| {},
            &CancelToken::new(),
        )
        .unwrap_err();
    assert!(matches!(err, MediaError::Io { .. }), "{err}");

    let broken = Ffmpeg::new(fake_as(&dir, "not-ffmpeg"));
    let input = dir.join("in.mp4");
    fs::write(&input, b"x").unwrap();
    let err = broken
        .extract_wav16k(
            &input,
            &dir.join("o.wav"),
            None,
            &mut |_| {},
            &CancelToken::new(),
        )
        .unwrap_err();
    assert!(
        matches!(err, MediaError::ProcessFailed { code: Some(64), ref stderr_tail, .. } if stderr_tail.contains("unknown role")),
        "{err}"
    );
    let missing = Ffmpeg::new(dir.join("nope").join(format!("ffmpeg{EXE}")));
    assert!(matches!(
        missing.extract_wav16k(
            &input,
            &dir.join("o.wav"),
            None,
            &mut |_| {},
            &CancelToken::new()
        ),
        Err(MediaError::Spawn { .. })
    ));
}

#[test]
fn real_ffmpeg_produces_16k_mono_when_available() {
    let Some(path) = find_in_path(&format!("ffmpeg{EXE}")) else {
        eprintln!("no ffmpeg on PATH: skipped");
        return;
    };
    let dir = temp_dir("real");
    // 1 s of 44.1 kHz stereo 16-bit sine-ish samples.
    let rate = 44_100u32;
    let mut data = Vec::new();
    for i in 0..rate {
        let s = ((i as f32 * 0.05).sin() * 8000.0) as i16;
        data.extend_from_slice(&s.to_le_bytes());
        data.extend_from_slice(&s.to_le_bytes());
    }
    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&rate.to_le_bytes());
    wav.extend_from_slice(&(rate * 4).to_le_bytes());
    wav.extend_from_slice(&4u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(data.len() as u32).to_le_bytes());
    wav.extend_from_slice(&data);
    let input = dir.join("-stereo 44k.wav");
    fs::write(&input, wav).unwrap();

    let out = dir.join("mono16k.wav");
    let mut last = None;
    let audio = Ffmpeg::new(path)
        .extract_wav16k(
            &input,
            &out,
            None,
            &mut |p| last = Some(p.clone()),
            &CancelToken::new(),
        )
        .unwrap();
    assert!((audio.duration_s.unwrap() - 1.0).abs() < 0.01);
    assert!(last.unwrap().done);
    let bytes = fs::read(&out).unwrap();
    let channels = u16::from_le_bytes(bytes[22..24].try_into().unwrap());
    let sample_rate = u32::from_le_bytes(bytes[24..28].try_into().unwrap());
    let bits = u16::from_le_bytes(bytes[34..36].try_into().unwrap());
    assert_eq!((channels, sample_rate, bits), (1, 16_000, 16));
    // ~1 s of 16 kHz 16-bit mono (+ header).
    assert!(
        (bytes.len() as i64 - 32_044).abs() < 2_000,
        "{}",
        bytes.len()
    );
}

#[test]
fn prepare_converts_a_local_file_and_can_be_cancelled() {
    let server = FileServer::start();
    let dir = temp_dir("prepare-file");
    let m = manager(&server, &dir.join("sidecars"), serve_ffmpeg(&server, None));
    let video = dir.join("réunion.mp4");
    fs::write(&video, b"not really a video").unwrap();
    assert_eq!(missing_sidecars(&m), [SidecarKind::Ffmpeg]);

    // Cancelled before the start: nothing is downloaded.
    let cancel = CancelToken::new();
    cancel.cancel();
    let err = prepare_audio(&m, &video, &dir.join("w"), &mut |_| {}, &cancel).unwrap_err();
    assert!(
        matches!(
            err,
            MediaError::Cancelled | MediaError::Download(DownloadError::Cancelled)
        ),
        "{err}"
    );
    assert!(m.locate(SidecarKind::Ffmpeg).is_none());

    let mut tools = 0;
    let mut extract = 0;
    let prepared = prepare_audio(
        &m,
        &video,
        &dir.join("w"),
        &mut |e| match e {
            PrepareEvent::Tool { .. } => tools += 1,
            PrepareEvent::Extract(_) => extract += 1,
        },
        &CancelToken::new(),
    )
    .unwrap();
    assert!(tools > 0 && extract > 0);
    assert_eq!(prepared.title, "réunion");
    assert_eq!(&fs::read(&prepared.wav).unwrap()[..4], b"RIFF");
    assert!(missing_sidecars(&m).is_empty());

    let err = prepare_audio(
        &m,
        &dir.join("absent.mp4"),
        &dir.join("w"),
        &mut |_| {},
        &CancelToken::new(),
    )
    .unwrap_err();
    assert!(matches!(err, MediaError::Io { .. }), "{err}");
}
