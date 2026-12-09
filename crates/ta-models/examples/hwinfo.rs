//! Prints the detected hardware and the three proposed configurations
//! (Léger / Équilibré / Qualité). Nothing is downloaded, no network access.
//!
//! ```text
//! cargo run -p ta-models --example hwinfo
//! cargo run -p ta-models --example hwinfo -- --models-dir D:\Modeles
//! cargo run -p ta-models --example hwinfo -- --simulate 6144 16384   # GPU 6 Go, 16 Go RAM
//! cargo run -p ta-models --example hwinfo -- --simulate 0 8192       # sans GPU
//! cargo run -p ta-models --example hwinfo -- --simulate 8192 8192 --ram-free 1331 --cc 6.1  # vieux PC
//! cargo run -p ta-models --example hwinfo -- --profile french --json
//! ```

use std::path::PathBuf;
use std::process::ExitCode;

use ta_core::lang::LanguageProfile;
use ta_models::calibration::{self, Configuration, Speed};
use ta_models::hardware::{DiskKind, HardwareInfo};
use ta_models::memory::{MemoryBudget, PlacementPlan, format_gb};
use ta_models::{Backend, Catalog, ComputeCapability};

/// The catalog is embedded so that the binary also works when copied alone.
const EMBEDDED_CATALOG: &str = include_str!("../../../models/catalog.json");

const USAGE: &str = "usage : hwinfo [--models-dir <dossier>] [--simulate <vram_mo> <ram_mo> \
                     [--ram-free <mo>] [--cc <majeur.mineur>]] \
                     [--profile fr_en_mixed|french|english|other] [--catalog <fichier>] [--json]";

struct Args {
    models_dir: Option<PathBuf>,
    simulate: Option<(u64, u64)>,
    /// Simulated free RAM (MB), with `--simulate`.
    ram_free: Option<u64>,
    /// Simulated CUDA compute capability, with `--simulate`.
    cc: Option<ComputeCapability>,
    profile: LanguageProfile,
    catalog: Option<PathBuf>,
    json: bool,
}

fn parse_args() -> Result<Args, String> {
    let mut args = Args {
        models_dir: None,
        simulate: None,
        ram_free: None,
        cc: None,
        profile: LanguageProfile::FrEnMixed,
        catalog: None,
        json: false,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        let mut value = |name: &str| it.next().ok_or(format!("{name} attend une valeur"));
        match arg.as_str() {
            "--models-dir" => args.models_dir = Some(value("--models-dir")?.into()),
            "--catalog" => args.catalog = Some(value("--catalog")?.into()),
            "--simulate" => {
                let vram = value("--simulate")?;
                let ram = value("--simulate")?;
                let parse = |s: &str| s.parse::<u64>().map_err(|e| format!("{s} : {e}"));
                args.simulate = Some((parse(&vram)?, parse(&ram)?));
            }
            "--ram-free" => {
                let v = value("--ram-free")?;
                args.ram_free = Some(v.parse().map_err(|e| format!("{v} : {e}"))?);
            }
            "--cc" => {
                let v = value("--cc")?;
                let (major, minor) = v
                    .split_once('.')
                    .and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?)))
                    .ok_or(format!("--cc attend majeur.mineur, par exemple 6.1 : {v}"))?;
                args.cc = Some(ComputeCapability::new(major, minor));
            }
            "--profile" => {
                args.profile = match value("--profile")?.as_str() {
                    "fr_en_mixed" => LanguageProfile::FrEnMixed,
                    "french" => LanguageProfile::French,
                    "english" => LanguageProfile::English,
                    "other" => LanguageProfile::Other { lang: None },
                    other => return Err(format!("profil inconnu : {other}")),
                }
            }
            "--json" => args.json = true,
            "-h" | "--help" => return Err(USAGE.to_owned()),
            other => return Err(format!("argument inconnu : {other}\n{USAGE}")),
        }
    }
    Ok(args)
}

fn main() -> ExitCode {
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    let catalog = match &args.catalog {
        Some(path) => Catalog::load(path),
        None => Catalog::from_json(EMBEDDED_CATALOG),
    };
    let catalog = match catalog {
        Ok(c) => c,
        Err(e) => {
            eprintln!("catalogue invalide : {e}");
            return ExitCode::FAILURE;
        }
    };
    let models_dir = args
        .models_dir
        .clone()
        .or_else(|| std::env::current_dir().ok());
    let hw = match args.simulate {
        Some((vram, ram)) => {
            let mut hw = HardwareInfo::synthetic(Some(vram), ram);
            if let Some(free) = args.ram_free {
                hw.ram_available_mb = free.min(ram);
            }
            if let Some(cc) = args.cc {
                for gpu in &mut hw.gpus {
                    gpu.compute_capability = Some(cc);
                }
            }
            hw
        }
        None => HardwareInfo::detect(models_dir.as_deref()),
    };
    let budget = MemoryBudget::from_hardware(&hw);
    let configs = match calibration::propose(&hw, &catalog, &args.profile) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("aucune configuration : {e}");
            return ExitCode::FAILURE;
        }
    };

    if args.json {
        let out = serde_json::json!({
            "hardware": hw,
            "budget": budget,
            "configurations": configs,
        });
        match serde_json::to_string_pretty(&out) {
            Ok(s) => println!("{s}"),
            Err(e) => {
                eprintln!("{e}");
                return ExitCode::FAILURE;
            }
        }
        return ExitCode::SUCCESS;
    }

    print_hardware(&hw, &budget);
    println!();
    let profile = match &args.profile {
        LanguageProfile::FrEnMixed => "français + anglais mélangés",
        LanguageProfile::French => "français",
        LanguageProfile::English => "anglais",
        LanguageProfile::Other { .. } => "autre langue (pas de direct)",
    };
    println!("=== Configurations proposées (profil {profile}) ===");
    for config in &configs {
        println!();
        print_config(config);
    }
    println!();
    println!(
        "Estimations indicatives (tailles du catalogue, à confirmer par le mini-benchmark). \
         Le choix final revient à l'utilisateur."
    );
    ExitCode::SUCCESS
}

fn backends(list: &[Backend]) -> String {
    if list.is_empty() {
        return "aucun".to_owned();
    }
    list.iter()
        .map(|b| format!("{b:?}").to_lowercase())
        .collect::<Vec<_>>()
        .join(", ")
}

fn print_hardware(hw: &HardwareInfo, budget: &MemoryBudget) {
    println!("=== Matériel détecté ===");
    println!("Système    : {} {}", hw.os, hw.arch);
    println!(
        "Processeur : {} cœurs ({} threads)",
        hw.cpu_cores, hw.cpu_threads
    );
    println!(
        "RAM        : {} (disponible {})",
        format_gb(hw.ram_total_mb),
        format_gb(hw.ram_available_mb)
    );
    if hw.gpus.is_empty() {
        println!("GPU        : aucun détecté");
    }
    for gpu in &hw.gpus {
        let free = gpu
            .vram_free_mb
            .map(|f| format!(", libre {}", format_gb(f)))
            .unwrap_or_default();
        let cc = gpu
            .compute_capability
            .map(|cc| format!(" — compute capability {}", cc.label()))
            .unwrap_or_default();
        let usable = if gpu.is_usable() {
            ""
        } else {
            " — non utilisé"
        };
        println!(
            "GPU        : {} [{}] — VRAM {}{free}{} — backends : {}{cc} — source : {:?}{usable}",
            gpu.name,
            gpu.vendor.label(),
            format_gb(gpu.vram_total_mb),
            if gpu.unified_memory {
                " (mémoire partagée)"
            } else {
                ""
            },
            backends(&gpu.backends),
            gpu.source,
        );
    }
    match &hw.models_disk {
        Some(disk) => {
            let kind = match disk.kind {
                DiskKind::Ssd => "SSD",
                DiskKind::Hdd => "HDD",
                DiskKind::Unknown => "type inconnu",
            };
            println!(
                "Disque     : {} ({kind}) — libre {} / {} — pour {}",
                disk.mount_point.display(),
                format_gb(disk.available_mb),
                format_gb(disk.total_mb),
                disk.path.display()
            );
        }
        None => println!("Disque     : non identifié"),
    }
    for note in &hw.notes {
        println!("Note       : {note}");
    }
    println!(
        "Budget     : VRAM {} et RAM {} utilisables (marges de sécurité et réserve système déduites)",
        format_gb(budget.vram_mb),
        format_gb(budget.ram_mb)
    );
}

fn print_phase(plan: &PlacementPlan) {
    if plan.models.is_empty() {
        return;
    }
    println!(
        "  {} — VRAM {} / {}, RAM {} / {}",
        plan.phase.label(),
        format_gb(plan.vram_used_mb()),
        format_gb(plan.vram_budget_mb),
        format_gb(plan.ram_used_mb()),
        format_gb(plan.ram_budget_mb)
    );
    for m in &plan.models {
        println!(
            "    {:<26} {:<42} {:<34} VRAM {:>8}  RAM {:>8}",
            m.role.label(),
            m.name,
            m.placement.label(),
            format_gb(m.vram_mb),
            format_gb(m.ram_mb)
        );
    }
}

fn print_config(config: &Configuration) {
    if let Some(reason) = &config.unavailable_reason {
        println!("[{}] — {reason}", config.tier.label());
        return;
    }
    let e = &config.estimate;
    println!(
        "[{}]{} — qualité {} ({}/5), direct {}, résumé {}",
        config.tier.label(),
        if config.recommended {
            " (recommandé)"
        } else {
            ""
        },
        e.quality_label(),
        e.quality,
        e.live.map_or("sans objet", Speed::label),
        e.summary.label()
    );
    print_phase(&config.plan.live);
    print_phase(&config.plan.post_meeting);
    for d in &config.downgrades {
        println!("  ↓ {d}");
    }
    for w in &config.warnings {
        println!("  ! {w}");
    }
    for w in config.plan.warnings() {
        println!("  ! {w}");
    }
}
