//! Sidecar lifecycle with a fake ffmpeg / yt-dlp / Deno (`ta-fake-sidecar`)
//! served by a local HTTP server (127.0.0.1): no Internet, no real sidecar.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ta_media::sidecar::find_in_path;
use ta_media::{
    AudioRequest, CancelToken, Ffmpeg, MediaError, MediaProgress, Packaging, SidecarKind,
    SidecarManager, SidecarSource, SubtitleRequest, YtDlp, YtDlpOptions, fetch_audio_16k,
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

/// Serves the three sidecars like their GitHub releases do.
fn serve_sidecars(server: &FileServer, ytdlp_sums: Option<String>) -> Vec<SidecarSource> {
    let fake = fake_bytes();
    let yt_asset = format!("yt-dlp{EXE}");
    server.route(&format!("/yt/{yt_asset}"), Route::file(fake.clone()));
    let sums = ytdlp_sums.unwrap_or_else(|| {
        format!(
            "{}  yt-dlp_linux\n{}  {yt_asset}\n",
            "1".repeat(64),
            sha256_bytes(&fake)
        )
    });
    server.route("/yt/SHA2-256SUMS", Route::file(sums.into_bytes()));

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
    server.route(
        "/ff/checksums.sha256",
        Route::file(format!("{}  ffmpeg.zip\n", sha256_bytes(&ff_zip)).into_bytes()),
    );
    server.route("/ff/ffmpeg.zip", Route::file(ff_zip));

    let deno_zip = zip_of(&[(&format!("deno{EXE}"), &fake)]);
    // PowerShell `Get-FileHash` layout, as published for Windows assets.
    let ps = format!(
        "\r\nAlgorithm       Hash                                                                   Path\r\n---------       ----                                                                   ----\r\nSHA256          {}       D:\\a\\deno\\deno\\target\\release\\deno.zip\r\n",
        sha256_bytes(&deno_zip).to_uppercase()
    );
    server.route("/deno/deno.zip.sha256sum", Route::file(ps.into_bytes()));
    server.route("/deno/deno.zip", Route::file(deno_zip));

    vec![
        SidecarSource {
            kind: SidecarKind::YtDlp,
            url: server.url(&format!("/yt/{yt_asset}")),
            asset: yt_asset,
            checksums_url: Some(server.url("/yt/SHA2-256SUMS")),
            sha256: None,
            packaging: Packaging::Executable,
        },
        SidecarSource {
            kind: SidecarKind::Ffmpeg,
            url: server.url("/ff/ffmpeg.zip"),
            asset: "ffmpeg.zip".into(),
            checksums_url: Some(server.url("/ff/checksums.sha256")),
            sha256: None,
            packaging: Packaging::Zip,
        },
        SidecarSource {
            kind: SidecarKind::Deno,
            url: server.url("/deno/deno.zip"),
            asset: "deno.zip".into(),
            checksums_url: Some(server.url("/deno/deno.zip.sha256sum")),
            sha256: None,
            packaging: Packaging::Zip,
        },
    ]
}

fn manager(server: &FileServer, dir: &Path, sources: Vec<SidecarSource>) -> SidecarManager {
    sources.into_iter().fold(
        SidecarManager::new(dir, downloader(server)).with_system_path(false),
        SidecarManager::with_source,
    )
}

#[test]
fn installs_updates_and_removes_sidecars() {
    let server = FileServer::start();
    let sources = serve_sidecars(&server, None);
    let dir = temp_dir("install");
    let m = manager(&server, &dir, sources);
    for kind in SidecarKind::ALL {
        assert!(m.locate(kind).is_none());
    }
    let mut events = 0;
    let records = m
        .install_missing(&mut |_, _| events += 1, &CancelToken::new())
        .unwrap();
    assert_eq!(records.len(), 3);
    assert!(events >= 3);

    let yt = m.status(SidecarKind::YtDlp);
    assert!(yt.managed);
    assert_eq!(yt.record.as_ref().unwrap().version, "2026.12.06");
    assert_eq!(yt.record.unwrap().sha256, sha256_bytes(&fake_bytes()));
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
    assert!(
        m.status(SidecarKind::Deno)
            .record
            .unwrap()
            .version
            .starts_with("deno 2.6.0")
    );
    assert!(!dir.join(".downloads/ffmpeg.zip").exists());

    let yt = m.ytdlp().unwrap();
    assert_eq!(
        yt.options().ffmpeg,
        Some(m.managed_path(SidecarKind::Ffmpeg))
    );
    assert_eq!(yt.options().deno, Some(m.managed_path(SidecarKind::Deno)));
    assert_eq!(yt.version().unwrap(), "2026.12.06");

    // Update = new download of the latest release; `-U` refreshes the record.
    let before = server.seen().len();
    m.install(SidecarKind::YtDlp, &mut |_| {}, &CancelToken::new())
        .unwrap();
    assert!(server.seen().len() > before);
    let updated = m.self_update_ytdlp(&CancelToken::new()).unwrap();
    assert_eq!(updated.version, "2026.12.06");

    // Nothing left to install.
    assert!(
        m.install_missing(&mut |_, _| {}, &CancelToken::new())
            .unwrap()
            .is_empty()
    );
    m.uninstall(SidecarKind::Deno).unwrap();
    assert!(m.locate(SidecarKind::Deno).is_none());
    assert!(m.status(SidecarKind::Deno).record.is_none());
}

#[test]
fn bad_or_missing_checksum_installs_nothing() {
    let server = FileServer::start();
    let wrong = format!("{}  yt-dlp{EXE}\n", "0".repeat(64));
    let sources = serve_sidecars(&server, Some(wrong));
    let dir = temp_dir("badsum");
    let m = manager(&server, &dir, sources.clone());
    let err = m
        .install(SidecarKind::YtDlp, &mut |_| {}, &CancelToken::new())
        .unwrap_err();
    assert!(
        matches!(
            err,
            MediaError::Download(DownloadError::ChecksumMismatch { .. })
        ),
        "{err}"
    );
    assert!(m.locate(SidecarKind::YtDlp).is_none());
    assert!(!dir.join("yt-dlp.new").exists());

    let server = FileServer::start();
    let sources = serve_sidecars(
        &server,
        Some(format!(
            "{}  other.exe\n{}  x\n",
            "1".repeat(64),
            "2".repeat(64)
        )),
    );
    let m = manager(&server, &temp_dir("nosum"), sources);
    let err = m
        .install(SidecarKind::YtDlp, &mut |_| {}, &CancelToken::new())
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
fn youtube_url_to_wav_and_subtitles() {
    let dir = temp_dir("youtube");
    let bin = dir.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let ffmpeg_path = fake_as(&bin, "ffmpeg");
    let ytdlp = YtDlp::new(
        fake_as(&bin, "yt-dlp"),
        YtDlpOptions {
            ffmpeg: Some(ffmpeg_path.clone()),
            deno: Some(fake_as(&bin, "deno")),
            cache_dir: Some(dir.join("cache")),
        },
    );
    let ffmpeg = Ffmpeg::new(ffmpeg_path);
    let url = "https://youtu.be/dQw4w9WgXcQ";

    let info = ytdlp.metadata(url, &CancelToken::new()).unwrap();
    assert_eq!(info.chapters.len(), 3);
    assert_eq!(info.subtitle_langs, vec!["en", "fr"]);

    let subs = ytdlp
        .subtitles(
            url,
            &dir.join("subs"),
            &SubtitleRequest::default(),
            &CancelToken::new(),
        )
        .unwrap();
    assert_eq!(subs.len(), 1);
    assert_eq!(
        (subs[0].lang.as_str(), subs[0].format.as_str()),
        ("fr", "vtt")
    );
    assert!(
        fs::read_to_string(&subs[0].path)
            .unwrap()
            .contains("Bonjour")
    );

    let mut downloading = 0;
    let mut converting = 0;
    let request = AudioRequest {
        url: url.into(),
        work_dir: dir.join("work"),
        wav_out: dir.join("out.wav"),
        keep_source: false,
    };
    let result = fetch_audio_16k(
        &ytdlp,
        &ffmpeg,
        &request,
        &mut |p| match p {
            MediaProgress::Downloading(d) => {
                downloading += 1;
                assert!(d.fraction().is_some());
            }
            MediaProgress::Converting(_) => converting += 1,
        },
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(result.info.title, "Réunion d'équipe — bilan T4");
    assert_eq!(downloading, 2);
    assert_eq!(converting, 4);
    assert!(result.audio.wav.is_file());
    assert!(
        !dir.join("work/dQw4w9WgXcQ.webm").exists(),
        "source removed"
    );

    // Rejected before anything is spawned.
    for bad in ["--exec calc.exe", "https://evil.example/watch?v=x", "-U"] {
        assert!(matches!(
            ytdlp.metadata(bad, &CancelToken::new()),
            Err(MediaError::InvalidUrl(_))
        ));
    }
}

/// Real ffmpeg when one is installed (Linux dev machine): skipped otherwise.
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
fn prepare_installs_missing_tools_then_fetches_the_video_audio() {
    use ta_media::{MediaInput, PrepareEvent, missing_sidecars, prepare_audio};

    let server = FileServer::start();
    let dir = temp_dir("prepare-url");
    let m = manager(
        &server,
        &dir.join("sidecars"),
        serve_sidecars(&server, None),
    );
    let input = MediaInput::Youtube("https://youtu.be/dQw4w9WgXcQ".into());
    assert_eq!(missing_sidecars(&m, &input).len(), 3);

    let mut steps: Vec<String> = Vec::new();
    let mut tools = Vec::new();
    let work = dir.join("work");
    let prepared = prepare_audio(
        &m,
        &input,
        &work,
        &mut |e| {
            let step = match &e {
                PrepareEvent::Tool { kind, count, .. } => {
                    assert_eq!(*count, 3);
                    if tools.last() != Some(kind) {
                        tools.push(*kind);
                    }
                    "tool"
                }
                PrepareEvent::Metadata { title, duration_s } => {
                    assert_eq!(title, "Réunion d'équipe — bilan T4");
                    assert_eq!(*duration_s, Some(212.0));
                    "metadata"
                }
                PrepareEvent::Video(_) => "video",
                PrepareEvent::Subtitles { .. } => "subtitles",
                PrepareEvent::Extract(_) => "extract",
            };
            if steps.last().map(String::as_str) != Some(step) {
                steps.push(step.into());
            }
        },
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(steps, ["tool", "metadata", "video", "extract"]);
    assert_eq!(tools, SidecarKind::ALL);
    assert!(missing_sidecars(&m, &input).is_empty());
    assert_eq!(prepared.title, "Réunion d'équipe — bilan T4");
    // The YouTube duration is the hint given to ffmpeg.
    assert_eq!(prepared.duration_s, Some(212.0));
    let chapters = prepared.chapters();
    assert_eq!(chapters.len(), 3);
    assert_eq!(chapters[1].title, "Budget 2027");
    assert_eq!((chapters[1].t0, chapters[1].t1), (61.5, 150.0));
    assert_eq!(&fs::read(&prepared.wav).unwrap()[..4], b"RIFF");
    assert!(prepared.wav.starts_with(&work));
    assert!(!work.join("download").exists(), "downloaded stream deleted");

    // Second run: nothing to install, no tool event.
    let mut tool_events = 0;
    prepare_audio(
        &m,
        &input,
        &work,
        &mut |e| tool_events += usize::from(matches!(e, PrepareEvent::Tool { .. })),
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(tool_events, 0);

    // A bad URL is refused before any download.
    let err = prepare_audio(
        &m,
        &MediaInput::Youtube("https://example.com/v".into()),
        &work,
        &mut |_| {},
        &CancelToken::new(),
    )
    .unwrap_err();
    assert!(matches!(err, MediaError::InvalidUrl(_)), "{err}");
}

#[test]
fn prepare_converts_a_local_file_and_can_be_cancelled() {
    use ta_media::{MediaInput, PrepareEvent, prepare_audio};

    let server = FileServer::start();
    let dir = temp_dir("prepare-file");
    let m = manager(
        &server,
        &dir.join("sidecars"),
        serve_sidecars(&server, None),
    );
    let video = dir.join("réunion.mp4");
    fs::write(&video, b"not really a video").unwrap();
    let input = MediaInput::File(video.clone());

    // Cancelled before the start: nothing is downloaded.
    let cancel = CancelToken::new();
    cancel.cancel();
    let err = prepare_audio(&m, &input, &dir.join("w"), &mut |_| {}, &cancel).unwrap_err();
    assert!(
        matches!(
            err,
            MediaError::Cancelled | MediaError::Download(DownloadError::Cancelled)
        ),
        "{err}"
    );
    assert!(m.locate(SidecarKind::Ffmpeg).is_none());

    // Only ffmpeg is needed for a file.
    let mut tools = std::collections::BTreeSet::new();
    let mut extract = 0;
    let prepared = prepare_audio(
        &m,
        &input,
        &dir.join("w"),
        &mut |e| match e {
            PrepareEvent::Tool { kind, .. } => {
                tools.insert(kind);
            }
            PrepareEvent::Extract(_) => extract += 1,
            other => panic!("unexpected {other:?}"),
        },
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(tools.into_iter().collect::<Vec<_>>(), [SidecarKind::Ffmpeg]);
    assert!(extract > 0);
    assert_eq!(prepared.title, "réunion");
    assert!(prepared.chapters().is_empty() && prepared.info.is_none());
    assert!(m.locate(SidecarKind::YtDlp).is_none());

    let err = prepare_audio(
        &m,
        &MediaInput::File(dir.join("absent.mp4")),
        &dir.join("w"),
        &mut |_| {},
        &CancelToken::new(),
    )
    .unwrap_err();
    assert!(matches!(err, MediaError::Io { .. }), "{err}");
}

#[test]
fn prepare_subtitles_downloads_only_the_subtitle_file() {
    use ta_media::{
        MediaInput, PrepareEvent, missing_sidecars, missing_subtitle_sidecars, prepare_audio_with,
        prepare_subtitles,
    };

    let server = FileServer::start();
    let dir = temp_dir("prepare-subs");
    let m = manager(
        &server,
        &dir.join("sidecars"),
        serve_sidecars(&server, None),
    );
    let url = "https://youtu.be/dQw4w9WgXcQ";
    assert_eq!(
        missing_subtitle_sidecars(&m),
        [SidecarKind::YtDlp, SidecarKind::Deno]
    );
    let work = dir.join("work");
    let mut tools = Vec::new();
    let mut chosen = None;
    let fetch = prepare_subtitles(
        &m,
        url,
        &work,
        &["fr".to_string()],
        &mut |e| match e {
            PrepareEvent::Tool { kind, count, .. } => {
                assert_eq!(count, 2);
                if tools.last() != Some(&kind) {
                    tools.push(kind);
                }
            }
            PrepareEvent::Metadata { .. } => {}
            PrepareEvent::Subtitles { lang, automatic } => chosen = Some((lang, automatic)),
            other => panic!("unexpected {other:?}"),
        },
        &CancelToken::new(),
    )
    .unwrap();
    // ffmpeg is not needed (nor installed) for subtitles.
    assert_eq!(tools, [SidecarKind::YtDlp, SidecarKind::Deno]);
    assert!(m.locate(SidecarKind::Ffmpeg).is_none());
    assert_eq!(chosen, Some(("fr".to_string(), false)));
    let track = fetch.track.as_ref().unwrap();
    assert_eq!(track.choice.key, "fr");
    assert_eq!(track.lines.len(), 1);
    assert_eq!(track.lines[0].text(), "Bonjour à tous");
    assert!(fetch.problem.is_none());
    assert_eq!(fetch.info.title, "Réunion d'équipe — bilan T4");
    assert_eq!(fetch.chapters().len(), 3);
    assert!(!work.join("subtitles").exists(), "subtitle folder removed");

    // Falling back to the audio afterwards reuses the metadata.
    let input = MediaInput::Youtube(url.into());
    assert_eq!(missing_sidecars(&m, &input), [SidecarKind::Ffmpeg]);
    let mut metadata = 0;
    let prepared = prepare_audio_with(
        &m,
        &input,
        &work,
        Some(fetch.info.clone()),
        &mut |e| metadata += usize::from(matches!(e, PrepareEvent::Metadata { .. })),
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(metadata, 1, "the title is still reported");
    assert_eq!(prepared.info.as_ref(), Some(&fetch.info));

    // Cancelled before anything runs.
    let cancel = CancelToken::new();
    cancel.cancel();
    let err = prepare_subtitles(&m, url, &work, &["fr".into()], &mut |_| {}, &cancel).unwrap_err();
    assert!(matches!(err, MediaError::Cancelled), "{err}");
    // A bad URL is refused before anything else.
    let err = prepare_subtitles(
        &m,
        "https://example.com/v",
        &work,
        &["fr".into()],
        &mut |_| {},
        &CancelToken::new(),
    )
    .unwrap_err();
    assert!(matches!(err, MediaError::InvalidUrl(_)), "{err}");
}

#[test]
fn frames_of_youtube_clips_and_local_videos() {
    use ta_media::frames::{capture_file_frame, capture_youtube_frame};
    let dir = temp_dir("frames");
    let bin = dir.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let ffmpeg_path = fake_as(&bin, "ffmpeg");
    let ytdlp = YtDlp::new(
        fake_as(&bin, "yt-dlp"),
        YtDlpOptions {
            ffmpeg: Some(ffmpeg_path.clone()),
            deno: None,
            cache_dir: None,
        },
    );
    let ffmpeg = Ffmpeg::new(ffmpeg_path);
    let work = dir.join("work");
    let out = dir.join("frames/a-388.jpg");
    let saved = capture_youtube_frame(
        &ytdlp,
        &ffmpeg,
        "https://youtu.be/dQw4w9WgXcQ",
        388.0,
        &work,
        &out,
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(saved, out);
    assert_eq!(&fs::read(&out).unwrap()[..2], [0xFF, 0xD8]);
    assert!(!work.exists(), "the clip is not kept");

    let video = dir.join("cours.mp4");
    fs::write(&video, b"video").unwrap();
    let local = dir.join("frames/b-12.jpg");
    capture_file_frame(&ffmpeg, &video, 12.0, &local, &CancelToken::new()).unwrap();
    assert!(local.is_file());

    // Past the end: no image, and no half-written file.
    let short = dir.join("short.mp4");
    fs::write(&short, b"video").unwrap();
    let none = dir.join("frames/c.jpg");
    assert!(capture_file_frame(&ffmpeg, &short, 999.0, &none, &CancelToken::new()).is_err());
    assert!(!none.exists());
}
