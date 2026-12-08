//! Spike S2 field tool: records the microphone and the system audio of a
//! video call into two synchronised WAV files.
//!
//! ```text
//! cargo run --release -p ta-audio --example record_meeting -- --seconds 30 --out ./rec
//! cargo run --release -p ta-audio --example record_meeting -- --minutes 30
//! cargo run --release -p ta-audio --example record_meeting -- --list
//! ```
//!
//! Options: `--seconds N` / `--minutes N` (default 30 s), `--out DIR`
//! (default `./rec`, a sub-folder is created per run), `--mic ID`,
//! `--system ID` (ids from `--list`, default devices otherwise).
//! Press Enter to stop early. Messages are in French: this tool is run by the
//! project owner.

use std::io::{BufRead, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use ta_audio::analysis::estimate_offset;
use ta_audio::recorder::{MIC_FILE, SYSTEM_FILE};
use ta_audio::{
    CaptureSource, DeviceSelector, Diagnostics, DualTrackRecorder, LoopbackSource, Manifest,
    MicSource, RecorderConfig, list_devices,
};
use ta_core::audio::Track;

struct Args {
    seconds: u64,
    out: String,
    mic: Option<String>,
    system: Option<String>,
    list: bool,
}

fn parse_args() -> Result<Args, String> {
    let mut args = Args {
        seconds: 30,
        out: "rec".into(),
        mic: None,
        system: None,
        list: false,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        let mut value = |name: &str| it.next().ok_or(format!("{name} attend une valeur"));
        match arg.as_str() {
            "--seconds" => {
                args.seconds = value("--seconds")?
                    .parse()
                    .map_err(|_| "--seconds attend un nombre")?;
            }
            "--minutes" => {
                let m: u64 = value("--minutes")?
                    .parse()
                    .map_err(|_| "--minutes attend un nombre")?;
                args.seconds = m * 60;
            }
            "--out" => args.out = value("--out")?,
            "--mic" => args.mic = Some(value("--mic")?),
            "--system" => args.system = Some(value("--system")?),
            "--list" => args.list = true,
            "-h" | "--help" => {
                return Err(
                    "usage : record_meeting [--seconds N | --minutes N] [--out DOSSIER] \
                     [--mic ID] [--system ID] [--list]"
                        .into(),
                );
            }
            other => return Err(format!("option inconnue : {other} (voir --help)")),
        }
    }
    Ok(args)
}

fn print_devices() {
    match list_devices() {
        Ok(devices) if devices.is_empty() => println!("Aucun périphérique audio trouvé."),
        Ok(devices) => {
            for d in devices {
                let kind = match d.track {
                    Track::Mic => "MICRO  ",
                    _ => "SORTIE ",
                };
                let default = if d.is_default { " (par défaut)" } else { "" };
                let unsupported = if d.capture_supported {
                    ""
                } else {
                    " [capture non prise en charge sur cet OS]"
                };
                println!("{kind} {}{default}{unsupported}", d.name);
                println!("        id : {}", d.id);
            }
        }
        Err(e) => println!("Impossible de lister les périphériques : {e}"),
    }
}

fn bar(dbfs: f32) -> String {
    // -60 dB .. 0 dB on 20 characters.
    let filled = (((dbfs + 60.0) / 60.0).clamp(0.0, 1.0) * 20.0).round() as usize;
    format!("{}{}", "#".repeat(filled), ".".repeat(20 - filled))
}

fn print_new_events(name: &str, diagnostics: &Diagnostics, seen: &mut usize) {
    let events = diagnostics.events();
    for e in events.iter().skip(*seen) {
        println!("   ! {name} : {:?}", e.kind);
    }
    *seen = events.len();
}

fn read_wav(path: &Path) -> Option<Vec<f32>> {
    let mut reader = hound::WavReader::open(path).ok()?;
    reader
        .samples::<i16>()
        .map(|s| s.map(|v| f32::from(v) / 32_768.0))
        .collect::<Result<Vec<_>, _>>()
        .ok()
}

/// Acoustic check: when the call is played on loudspeakers, the mic hears
/// the system audio. The offset between both tracks at the start and at the
/// end gives the real drift.
fn acoustic_check(dir: &Path) {
    println!();
    println!("Vérification acoustique (utile seulement si le son sortait des haut-parleurs) :");
    let (Some(mic), Some(sys)) = (
        read_wav(&dir.join(MIC_FILE)),
        read_wav(&dir.join(SYSTEM_FILE)),
    ) else {
        println!("   fichiers illisibles, vérification ignorée");
        return;
    };
    let rate = 16_000_usize;
    let len = mic.len().min(sys.len());
    let window = (60 * rate).min(len / 2);
    if window < 10 * rate {
        println!("   enregistrement trop court (il faut au moins 20 s)");
        return;
    }
    let start = (5 * rate).min(len - 2 * window);
    let end = len - window;
    let first = estimate_offset(
        &sys[start..start + window],
        &mic[start..start + window],
        16_000,
        0.5,
    );
    let last = estimate_offset(&sys[end..], &mic[end..], 16_000, 0.5);
    match (first, last) {
        (Some(a), Some(b)) if a.correlation > 0.3 && b.correlation > 0.3 => {
            let drift_ms = (b.lag_s - a.lag_s) * 1e3;
            println!(
                "   décalage micro/système au début : {:+.1} ms (corrélation {:.2})",
                a.lag_s * 1e3,
                a.correlation
            );
            println!(
                "   décalage micro/système à la fin : {:+.1} ms (corrélation {:.2})",
                b.lag_s * 1e3,
                b.correlation
            );
            let verdict = if drift_ms.abs() < 50.0 {
                "OK"
            } else {
                "TROP ÉLEVÉE"
            };
            println!("   dérive acoustique : {drift_ms:+.1} ms -> {verdict} (objectif < 50 ms)");
        }
        _ => println!(
            "   pas assez de son commun aux deux pistes (casque ?) : vérification impossible, \
             ce n'est pas une erreur"
        ),
    }
}

fn print_summary(manifest: &Manifest) {
    println!();
    println!("Résumé :");
    for t in &manifest.tracks {
        let name = match t.track {
            Track::Mic => "micro  ",
            _ => "système",
        };
        println!(
            "   {name} : {:.1} s, périphérique « {} », correction d'horloge {:+.0} ppm, \
             silence ajouté {:.1} s, réouvertures {}",
            t.duration_s,
            t.device.name,
            t.capture.rate_adjust_ppm,
            t.capture.filled_seconds + t.gap_padding_s,
            t.capture.reopen_count,
        );
    }
    match manifest.sync.drift_ms {
        Some(d) => {
            let verdict = if d.abs() < 50.0 {
                "OK"
            } else {
                "TROP ÉLEVÉE"
            };
            println!(
                "   dérive mesurée entre les pistes : {d:+.1} ms (max {:.1} ms) -> {verdict}",
                manifest.sync.max_abs_drift_ms.unwrap_or(0.0)
            );
        }
        None => println!("   dérive : non mesurable (enregistrement trop court)"),
    }
    if !manifest.events.is_empty() {
        println!(
            "   {} événement(s) dans manifest.json",
            manifest.events.len()
        );
    }
}

fn main() {
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    };
    if args.list {
        print_devices();
        return;
    }

    let mic = match MicSource::new(DeviceSelector::from_option(args.mic.as_deref())) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("ERREUR micro : {e}");
            eprintln!(
                "Vérifiez qu'un micro est branché et autorisé (Paramètres > Confidentialité > Microphone)."
            );
            std::process::exit(1);
        }
    };
    let system = match LoopbackSource::new(DeviceSelector::from_option(args.system.as_deref())) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("ERREUR son système : {e}");
            std::process::exit(1);
        }
    };
    let mic_diag = mic.diagnostics();
    let sys_diag = system.diagnostics();
    println!("Micro   : {}", ta_core::audio::AudioSource::info(&mic).name);
    println!(
        "Système : {}",
        ta_core::audio::AudioSource::info(&system).name
    );

    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let dir = Path::new(&args.out).join(format!("enregistrement-{stamp}"));
    let mut recorder =
        DualTrackRecorder::new(Box::new(mic), Box::new(system), RecorderConfig::new(&dir));
    if let Err(e) = recorder.start() {
        eprintln!("ERREUR au démarrage : {e}");
        std::process::exit(1);
    }

    let stop_early = Arc::new(AtomicBool::new(false));
    {
        let stop_early = stop_early.clone();
        std::thread::spawn(move || {
            let mut line = String::new();
            let _ = std::io::stdin().lock().read_line(&mut line);
            stop_early.store(true, Ordering::SeqCst);
        });
    }

    println!(
        "Enregistrement pendant {} s dans {} — appuyez sur Entrée pour arrêter avant.",
        args.seconds,
        dir.display()
    );
    let started = Instant::now();
    let total = Duration::from_secs(args.seconds);
    let (mut mic_seen, mut sys_seen) = (0, 0);
    while started.elapsed() < total && !stop_early.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_secs(1));
        let s = recorder.status();
        let drift = s
            .drift_ms
            .map(|d| format!("{d:+.1} ms"))
            .unwrap_or_else(|| "…".into());
        println!(
            "[{:>5.0} s] micro {:>6.1} dB {} | système {:>6.1} dB {} | dérive {drift}",
            s.elapsed_s,
            s.mic.rms_dbfs,
            bar(s.mic.rms_dbfs),
            s.system.rms_dbfs,
            bar(s.system.rms_dbfs),
        );
        print_new_events("micro", &mic_diag, &mut mic_seen);
        print_new_events("système", &sys_diag, &mut sys_seen);
        if let Some(e) = s.error {
            println!("   ! erreur d'écriture : {e}");
        }
        let _ = std::io::stdout().flush();
    }

    println!("Arrêt…");
    match recorder.stop() {
        Ok(manifest) => {
            print_summary(&manifest);
            acoustic_check(&dir);
        }
        Err(e) => eprintln!("ERREUR à l'arrêt : {e}"),
    }
    println!();
    println!("Fichiers : {}", dir.display());
    println!("   {MIC_FILE}, {SYSTEM_FILE}, manifest.json");
}
