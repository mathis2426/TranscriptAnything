//! Spike S5: inject a French/English sentence into the focused application,
//! then erase it with Backspace.
//!
//! ```text
//! cargo run -p ta-dictate --example inject_test            # clipboard + Ctrl+V
//! cargo run -p ta-dictate --example inject_test -- --typing  # key presses
//! cargo run -p ta-dictate --example inject_test -- --french  # French spacing
//! ```
//!
//! You have 5 seconds to click in Notepad, Word, Teams… The sentence is
//! injected, stays 3 seconds, then is erased. Copy something beforehand to
//! check that the clipboard is restored.

use std::io::Write;
use std::process::ExitCode;
use std::thread::sleep;
use std::time::{Duration, Instant};

use ta_dictate::{
    DictationEvent, FrenchSpacing, InjectionMachine, InjectionMethod, InjectorOptions,
    MachineConfig, NormalizeOptions, system_injector,
};

const SENTENCE: &str = "Ça marche : on doit push la feature avant la deadline, déjà testé ?";

fn countdown(label: &str, seconds: u64) {
    for s in (1..=seconds).rev() {
        print!("\r{label} {s} s… ");
        let _ = std::io::stdout().flush();
        sleep(Duration::from_secs(1));
    }
    println!("\r{label} maintenant.   ");
}

fn clipboard_text() -> Option<String> {
    arboard::Clipboard::new().ok()?.get_text().ok()
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let typing = args.iter().any(|a| a == "--typing");
    let french = args.iter().any(|a| a == "--french");

    let options = InjectorOptions {
        method: if typing {
            InjectionMethod::Typing
        } else {
            InjectionMethod::Clipboard
        },
        ..InjectorOptions::default()
    };
    let mut machine = InjectionMachine::new(MachineConfig {
        normalize: NormalizeOptions {
            french_spacing: if french {
                FrenchSpacing::NoBreakSpace
            } else {
                FrenchSpacing::Off
            },
            ..NormalizeOptions::default()
        },
        ..MachineConfig::default()
    });

    println!("=== Transcript Anything — test d'injection (spike S5) ===");
    println!(
        "Méthode : {}",
        if typing {
            "frappe caractère par caractère"
        } else {
            "presse-papier + Ctrl+V (restauration du presse-papier)"
        }
    );
    println!("Phrase  : « {SENTENCE} »");
    println!();
    println!("Cliquez dans la zone de texte de Bloc-notes, Word, Teams…");
    let clipboard_before = clipboard_text();

    countdown("Injection dans", 5);
    let actions = machine.handle_all([
        DictationEvent::Start,
        DictationEvent::Cleaned {
            segment_id: 1,
            text: SENTENCE.to_string(),
        },
        DictationEvent::End,
    ]);
    let mut injector = match system_injector(&options) {
        Ok(injector) => injector,
        Err(e) => {
            eprintln!("ÉCHEC : impossible d'initialiser l'injection : {e}");
            eprintln!(
                "(macOS : autorisez le terminal dans Réglages > Confidentialité > Accessibilité.)"
            );
            return ExitCode::FAILURE;
        }
    };
    let started = Instant::now();
    if let Err(e) = injector.apply(&actions) {
        eprintln!("ÉCHEC de l'injection : {e}");
        return ExitCode::FAILURE;
    }
    let injected = machine
        .history()
        .last()
        .map(|r| r.text.clone())
        .unwrap_or_default();
    println!(
        "Injecté : {} caractères en {} ms (attente de restauration du presse-papier comprise).",
        machine.history().last_len(),
        started.elapsed().as_millis()
    );
    println!("Texte envoyé : {injected:?}");

    if !typing {
        let after = clipboard_text();
        if after == clipboard_before {
            println!("Presse-papier : restauré à l'identique. OK");
        } else {
            println!("Presse-papier : DIFFÉRENT de l'état initial (à signaler).");
        }
    }

    countdown("Effacement (« efface ça ») dans", 3);
    let erase = machine.handle(DictationEvent::Erase);
    if let Err(e) = injector.apply(&erase) {
        eprintln!("ÉCHEC de l'effacement : {e}");
        return ExitCode::FAILURE;
    }
    println!("Effacé : {erase:?}");
    println!();
    println!("Résultat attendu : la phrase est apparue avec ses accents, puis a été effacée");
    println!("entièrement, sans toucher au texte qui se trouvait avant.");
    ExitCode::SUCCESS
}
