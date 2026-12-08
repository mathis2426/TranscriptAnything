//! Media lab (spike S6, Windows test kit): downloads the sidecars, then turns
//! a YouTube URL or a local video into a 16 kHz mono WAV and prints the
//! metadata and timings (target: URL → WAV in < 30 s for 10 min of video).
//!
//! ```text
//! media_lab --setup                       download yt-dlp, ffmpeg (LGPL), Deno
//! media_lab --status                      installed versions
//! media_lab --update-ytdlp                new download of the latest yt-dlp
//! media_lab --url https://youtu.be/...    URL → metadata (+ subtitles) → WAV
//! media_lab --file C:\video.mp4           local file → WAV
//! ```
//! Options: `--dir <sidecars>` (default `sidecars`), `--out <dir>` (default
//! `media-lab`), `--subs` (also fetch existing fr/en subtitles),
//! `--keep-source`. A JSON report is written to `<out>/rapport-media.json`.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use serde_json::json;
use ta_media::{
    AudioRequest, CancelToken, MediaProgress, SidecarKind, SidecarManager, SubtitleRequest,
    YOUTUBE_TOS_WARNING_FR, fetch_audio_16k,
};
use ta_models::download::{Downloader, DownloaderConfig, Progress};

struct Args {
    setup: bool,
    status: bool,
    update: bool,
    url: Option<String>,
    file: Option<PathBuf>,
    dir: PathBuf,
    out: PathBuf,
    subs: bool,
    keep_source: bool,
}

fn parse_args() -> Result<Args, String> {
    let mut a = Args {
        setup: false,
        status: false,
        update: false,
        url: None,
        file: None,
        dir: PathBuf::from("sidecars"),
        out: PathBuf::from("media-lab"),
        subs: false,
        keep_source: false,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        let mut value = |name: &str| it.next().ok_or(format!("{name} attend une valeur"));
        match arg.as_str() {
            "--setup" => a.setup = true,
            "--status" => a.status = true,
            "--update-ytdlp" => a.update = true,
            "--url" => a.url = Some(value("--url")?),
            "--file" => a.file = Some(PathBuf::from(value("--file")?)),
            "--dir" => a.dir = PathBuf::from(value("--dir")?),
            "--out" => a.out = PathBuf::from(value("--out")?),
            "--subs" => a.subs = true,
            "--keep-source" => a.keep_source = true,
            "-h" | "--help" => return Err(String::new()),
            other => return Err(format!("option inconnue : {other}")),
        }
    }
    if !(a.setup || a.status || a.update || a.url.is_some() || a.file.is_some()) {
        return Err(String::new());
    }
    Ok(a)
}

fn print_download(kind: SidecarKind, p: &Progress) {
    let pct = p
        .fraction()
        .map_or("?".to_string(), |f| format!("{:.0}", f * 100.0));
    eprint!(
        "\r  {kind} : {pct} % ({:.1} Mo, {:.1} Mo/s)      ",
        p.downloaded as f64 / 1e6,
        p.bytes_per_sec / 1e6
    );
}

fn print_status(m: &SidecarManager) {
    for kind in SidecarKind::ALL {
        let s = m.status(kind);
        let what = match (&s.record, &s.path) {
            (Some(r), _) => format!("{} (installé par l'app)", r.version),
            (None, Some(p)) => format!("trouvé dans le PATH : {}", p.display()),
            (None, None) => "absent".to_string(),
        };
        println!("  {kind:7} {what}");
    }
}

fn run(a: &Args) -> Result<serde_json::Value, String> {
    let downloader = Downloader::new(DownloaderConfig::default());
    let manager = SidecarManager::new(&a.dir, downloader);
    let cancel = CancelToken::new();
    let mut report = json!({ "sidecars_dir": a.dir.display().to_string() });

    if a.setup || a.update {
        println!("Téléchargement des outils dans {} ...", a.dir.display());
        if a.update {
            let r = manager
                .install(
                    SidecarKind::YtDlp,
                    &mut |p| print_download(SidecarKind::YtDlp, p),
                    &cancel,
                )
                .map_err(|e| e.to_string())?;
            eprintln!();
            println!("  yt-dlp mis à jour : {}", r.version);
        }
        if a.setup {
            let t0 = Instant::now();
            manager
                .install_missing(&mut print_download, &cancel)
                .map_err(|e| e.to_string())?;
            eprintln!();
            report["setup_s"] = json!(t0.elapsed().as_secs_f64());
        }
    }
    if a.status || a.setup || a.update {
        print_status(&manager);
    }
    report["sidecars"] = json!(
        SidecarKind::ALL
            .iter()
            .map(|k| manager.status(*k))
            .collect::<Vec<_>>()
    );

    let ffmpeg = || {
        manager
            .ffmpeg()
            .map_err(|e| format!("{e} (lancez d'abord --setup)"))
    };
    std::fs::create_dir_all(&a.out).map_err(|e| e.to_string())?;

    if let Some(url) = &a.url {
        println!("\n{YOUTUBE_TOS_WARNING_FR}\n");
        let ytdlp = manager
            .ytdlp()
            .map_err(|e| format!("{e} (lancez d'abord --setup)"))?;
        let ffmpeg = ffmpeg()?;
        let t0 = Instant::now();
        if a.subs {
            let subs = ytdlp
                .subtitles(
                    url,
                    &a.out.join("sous-titres"),
                    &SubtitleRequest::default(),
                    &cancel,
                )
                .map_err(|e| e.to_string())?;
            println!("Sous-titres existants : {}", subs.len());
            for s in &subs {
                println!("  {} ({}) → {}", s.lang, s.format, s.path.display());
            }
            report["subtitles"] = json!(subs);
        }
        let request = AudioRequest {
            url: url.clone(),
            work_dir: a.out.join("telechargement"),
            wav_out: a.out.join("youtube-16k.wav"),
            keep_source: a.keep_source,
        };
        let mut download_done: Option<f64> = None;
        let result = fetch_audio_16k(
            &ytdlp,
            &ffmpeg,
            &request,
            &mut |p| match p {
                MediaProgress::Downloading(d) => eprint!(
                    "\r  téléchargement : {} %   ",
                    d.fraction()
                        .map_or("?".into(), |f| format!("{:.0}", f * 100.0))
                ),
                MediaProgress::Converting(c) => {
                    if download_done.is_none() {
                        download_done = Some(t0.elapsed().as_secs_f64());
                    }
                    eprint!(
                        "\r  conversion 16 kHz : {} %   ",
                        c.fraction()
                            .map_or("?".into(), |f| format!("{:.0}", f * 100.0))
                    )
                }
            },
            &cancel,
        )
        .map_err(|e| e.to_string())?;
        eprintln!();
        let total = t0.elapsed().as_secs_f64();
        let info = &result.info;
        println!("Titre    : {}", info.title);
        println!("Durée    : {:.0} s", info.duration_s.unwrap_or(0.0));
        println!("Chapitres: {}", info.chapters.len());
        for c in &info.chapters {
            println!("  {:>6.0} s  {}", c.start_s, c.title);
        }
        println!(
            "Sous-titres : {:?} ; automatiques : {} langue(s)",
            info.subtitle_langs,
            info.automatic_caption_langs.len()
        );
        println!("WAV      : {}", result.audio.wav.display());
        println!("Temps total : {total:.1} s");
        report["youtube"] = json!({
            "info": info,
            "wav": result.audio.wav,
            "download_s": download_done,
            "total_s": total,
            "seconds_per_10_min": info.duration_s.map(|d| total * 600.0 / d.max(1.0)),
        });
    }

    if let Some(file) = &a.file {
        let ffmpeg = ffmpeg()?;
        let out = a.out.join(format!(
            "{}-16k.wav",
            file.file_stem().and_then(|s| s.to_str()).unwrap_or("audio")
        ));
        let t0 = Instant::now();
        let audio = ffmpeg
            .extract_wav16k(
                file,
                &out,
                None,
                &mut |p| {
                    eprint!(
                        "\r  conversion 16 kHz : {} %   ",
                        p.fraction()
                            .map_or("?".into(), |f| format!("{:.0}", f * 100.0))
                    )
                },
                &cancel,
            )
            .map_err(|e| e.to_string())?;
        eprintln!();
        let secs = t0.elapsed().as_secs_f64();
        println!("WAV : {} ({secs:.1} s)", audio.wav.display());
        report["file"] = json!({
            "input": file,
            "wav": audio.wav,
            "duration_s": audio.duration_s,
            "convert_s": secs,
        });
    }
    Ok(report)
}

fn main() -> ExitCode {
    let args = match parse_args() {
        Ok(a) => a,
        Err(msg) => {
            if !msg.is_empty() {
                eprintln!("{msg}\n");
            }
            eprintln!(
                "usage : media_lab [--setup] [--status] [--update-ytdlp] [--url URL [--subs]] \
                 [--file VIDEO] [--dir SIDECARS] [--out DOSSIER] [--keep-source]"
            );
            return ExitCode::from(2);
        }
    };
    match run(&args) {
        Ok(report) => {
            let path = Path::new(&args.out).join("rapport-media.json");
            let text = serde_json::to_string_pretty(&report).unwrap_or_default();
            if std::fs::create_dir_all(&args.out).is_ok() && std::fs::write(&path, text).is_ok() {
                println!("Rapport : {}", path.display());
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("\nERREUR : {e}");
            ExitCode::FAILURE
        }
    }
}
