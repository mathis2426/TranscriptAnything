//! LLM lab (spike S3): starts llama-server with a placement plan (or uses an
//! existing Ollama), then measures load time, tokens/s and latency of a
//! reference dictation cleaning and of a mini map-reduce summary.
//!
//! ```text
//! cargo run -p ta-llm --release --example llm_lab -- \
//!     --server C:\llama\llama-server.exe --model C:\models\Qwen3.5-4B-Q4_K_M.gguf --placement gpu
//! cargo run -p ta-llm --release --example llm_lab -- \
//!     --endpoint http://127.0.0.1:11434/v1 --model-name qwen3.5:4b
//! ```
//!
//! Options: `--placement gpu|hybrid:N|cpu|mmap`, `--moe-cpu N|all`,
//! `--ctx N`, `--load-mode auto|none|mlock`, `--threads N`, `--runs N`,
//! `--lan` (allow a LAN endpoint), `--skip-summary`; arguments after `--`
//! are passed to llama-server as is.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use ta_core::audio::Track;
use ta_core::edit::apply_edits;
use ta_core::llm::{LlmClient, LlmRequest};
use ta_core::transcript::{Segment, SegmentState, Speaker, SpeakerId, Word};
use ta_llm::{
    ChatResponse, CleanMode, CleanOptions, ClientConfig, EndpointPolicy, LlamaServer,
    LlamaServerConfig, LlmOutcome, LoadMode, MoeOffload, OpenAiCompatClient, Placement,
    SummaryOptions, clean_segment_report, summarize_segments,
};

/// Reference dictation: (verbatim, expected cleaned text).
const DICTATION: &[(&str, &str)] = &[
    (
        "euh rendez-vous lundi , non pardon , mardi à 10 heures",
        "rendez-vous mardi à 10 heures",
    ),
    (
        "on doit push la feature mercredi je veux dire jeudi avant la deadline",
        "on doit push la feature jeudi avant la deadline",
    ),
    (
        "send the report to John I mean Paul by Friday",
        "send the report to Paul by Friday",
    ),
    (
        "réserve la salle B scratch that la salle C pour la démo",
        "la salle C pour la démo",
    ),
    (
        "we need three no wait four licenses for the team",
        "we need four licenses for the team",
    ),
    (
        "je ne veux pas de réunion lundi",
        "je ne veux pas de réunion lundi",
    ),
    ("I actually enjoyed the demo", "I actually enjoyed the demo"),
    (
        "il est plutôt content du merge de la pull request",
        "il est plutôt content du merge de la pull request",
    ),
];

/// Mini meeting: (speaker, text), one line every 20 s.
const MEETING: &[(u32, &str)] = &[
    (
        0,
        "Bonjour à tous, on fait le point sur la release 2.3 et sur le budget cloud.",
    ),
    (
        1,
        "Côté release, la feature d'export Notion est mergée, il reste les tests end-to-end.",
    ),
    (0, "OK. Qui s'occupe des tests end-to-end ?"),
    (1, "Je peux les faire, je pense finir d'ici mercredi."),
    (
        0,
        "Parfait, donc Karim fait les tests end-to-end pour mercredi.",
    ),
    (
        1,
        "Par contre on a un bug sur Windows avec le loopback WASAPI, je n'ai pas encore la cause.",
    ),
    (
        0,
        "On décide de ne pas bloquer la release pour ça, on le documente comme known issue.",
    ),
    (1, "D'accord, je rédige la note de version."),
    (
        0,
        "Passons au budget cloud : la facture GPU a doublé ce mois-ci.",
    ),
    (
        1,
        "C'est le job de benchmark qui tourne toutes les nuits, on pourrait le passer en hebdo.",
    ),
    (
        0,
        "Bonne idée, on passe le benchmark en hebdomadaire à partir de lundi.",
    ),
    (
        1,
        "Il faudra prévenir l'équipe data, je ne sais pas qui est le contact.",
    ),
    (
        0,
        "Je vais demander à Sophie qui est le bon contact. On se revoit jeudi.",
    ),
];

struct Args {
    server: Option<String>,
    model: Option<String>,
    endpoint: Option<String>,
    model_name: String,
    placement: Placement,
    moe: MoeOffload,
    ctx: u32,
    load_mode: LoadMode,
    threads: Option<u32>,
    runs: usize,
    lan: bool,
    skip_summary: bool,
    extra: Vec<String>,
}

fn usage() -> ! {
    eprintln!(
        "usage:\n  llm_lab --server <llama-server> --model <file.gguf> [--placement gpu|hybrid:N|cpu|mmap]\n          [--moe-cpu N|all] [--ctx N] [--load-mode auto|none|mlock] [--threads N] [--runs N] [-- <llama-server args>]\n  llm_lab --endpoint http://127.0.0.1:11434/v1 --model-name <ollama model> [--lan] [--runs N]"
    );
    std::process::exit(2)
}

fn parse_args() -> Args {
    let mut a = Args {
        server: None,
        model: None,
        endpoint: None,
        model_name: "local".into(),
        placement: Placement::Gpu,
        moe: MoeOffload::None,
        ctx: 8192,
        load_mode: LoadMode::Auto,
        threads: None,
        runs: 3,
        lan: false,
        skip_summary: false,
        extra: Vec::new(),
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        let mut val = || it.next().unwrap_or_else(|| usage());
        match arg.as_str() {
            "--server" => a.server = Some(val()),
            "--model" => a.model = Some(val()),
            "--endpoint" => a.endpoint = Some(val()),
            "--model-name" => a.model_name = val(),
            "--placement" => a.placement = Placement::parse(&val()).unwrap_or_else(|| usage()),
            "--moe-cpu" => {
                a.moe = match val().as_str() {
                    "all" => MoeOffload::AllExperts,
                    n => MoeOffload::FirstLayers(n.parse().unwrap_or_else(|_| usage())),
                }
            }
            "--ctx" => a.ctx = val().parse().unwrap_or_else(|_| usage()),
            "--load-mode" => {
                a.load_mode = match val().as_str() {
                    "auto" => LoadMode::Auto,
                    "none" => LoadMode::NoMmap,
                    "mlock" => LoadMode::Mlock,
                    _ => usage(),
                }
            }
            "--threads" => a.threads = Some(val().parse().unwrap_or_else(|_| usage())),
            "--runs" => a.runs = val().parse().unwrap_or_else(|_| usage()),
            "--lan" => a.lan = true,
            "--skip-summary" => a.skip_summary = true,
            "--" => {
                a.extra = it.by_ref().collect();
            }
            "-h" | "--help" => usage(),
            _ => usage(),
        }
    }
    if a.endpoint.is_none() && (a.server.is_none() || a.model.is_none()) {
        usage();
    }
    a
}

/// Records every [`ChatResponse`] to report tokens/s.
struct Metered {
    inner: OpenAiCompatClient,
    responses: Mutex<Vec<ChatResponse>>,
}

impl LlmClient for Metered {
    fn model_id(&self) -> String {
        self.inner.model_id()
    }
    fn complete(&self, req: &LlmRequest) -> ta_core::Result<String> {
        let r = self.inner.chat(req)?;
        let content = r.content.clone();
        self.responses.lock().unwrap().push(r);
        Ok(content)
    }
}

impl Metered {
    fn take(&self) -> Vec<ChatResponse> {
        std::mem::take(&mut *self.responses.lock().unwrap())
    }
}

fn words(text: &str) -> Vec<Word> {
    text.split(' ')
        .enumerate()
        .map(|(i, t)| Word::new(t, i as f64 * 0.3, i as f64 * 0.3 + 0.25))
        .collect()
}

fn percentile(sorted: &[Duration], p: f64) -> Duration {
    if sorted.is_empty() {
        return Duration::ZERO;
    }
    let i = ((sorted.len() - 1) as f64 * p).round() as usize;
    sorted[i]
}

fn speed(responses: &[ChatResponse]) -> String {
    let tps: Vec<f64> = responses
        .iter()
        .filter_map(ChatResponse::tokens_per_second)
        .collect();
    let prompt: Vec<f64> = responses
        .iter()
        .filter_map(|r| r.timings.map(|t| t.prompt_per_second))
        .filter(|v| *v > 0.0)
        .collect();
    let avg = |v: &[f64]| v.iter().sum::<f64>() / v.len().max(1) as f64;
    let mut s = format!("génération {:.1} tok/s", avg(&tps));
    if !prompt.is_empty() {
        s.push_str(&format!(", prompt {:.0} tok/s", avg(&prompt)));
    }
    s
}

fn main() {
    let args = parse_args();
    let mut _server = None;
    let client = if let Some(endpoint) = &args.endpoint {
        let mut cfg = ClientConfig::new(endpoint.clone(), args.model_name.clone());
        if args.lan {
            cfg.policy = EndpointPolicy::UserLocalNetwork;
        }
        let client = OpenAiCompatClient::new(cfg).unwrap_or_else(|e| {
            eprintln!("endpoint refusé : {e}");
            std::process::exit(1)
        });
        println!(
            "== Endpoint existant : {endpoint} (modèle {})",
            args.model_name
        );
        match client.list_models() {
            Ok(models) => println!("   modèles servis : {}", models.join(", ")),
            Err(e) => println!("   /v1/models indisponible : {e}"),
        }
        client
    } else {
        let mut cfg = LlamaServerConfig::new(
            args.server.clone().unwrap_or_default(),
            args.model.clone().unwrap_or_default(),
            args.placement,
        );
        cfg.moe = args.moe;
        cfg.ctx_size = args.ctx;
        cfg.load_mode = args.load_mode;
        cfg.threads = args.threads;
        cfg.extra_args = args.extra.iter().map(Into::into).collect();
        cfg.startup_timeout = Duration::from_secs(600);
        println!(
            "== llama-server : placement {:?}, MoE {:?}, contexte {}, chargement {:?}",
            cfg.placement, cfg.moe, cfg.ctx_size, cfg.load_mode
        );
        let server = LlamaServer::start(&cfg).unwrap_or_else(|e| {
            eprintln!("échec du démarrage : {e}");
            std::process::exit(1)
        });
        println!(
            "   prêt en {:.1} s sur le port {} (pid {:?})",
            server.startup_time().as_secs_f64(),
            server.port(),
            server.pid()
        );
        for line in server
            .log_tail(200)
            .iter()
            .filter(|l| {
                let l = l.to_lowercase();
                l.contains("offload")
                    || l.contains("buffer size")
                    || l.contains("cuda")
                    || l.contains("vulkan")
                    || l.contains("kv self size")
                    || l.contains("kv buffer")
            })
            .take(12)
        {
            println!("   | {line}");
        }
        let client = server.client().expect("loopback client");
        _server = Some(server);
        client
    };
    let llm = Metered {
        inner: client,
        responses: Mutex::default(),
    };

    // Warm-up: first call pays the system prompt processing.
    let warm = clean_segment_report(
        Some(&llm),
        &words("euh bonjour je je teste"),
        &[],
        &CleanOptions::new(CleanMode::Dictation),
    );
    println!(
        "\n== Échauffement : {:.0} ms",
        warm.llm_time.as_secs_f64() * 1000.0
    );
    llm.take();

    println!(
        "\n== Nettoyage de dictée ({} énoncés × {} essais)",
        DICTATION.len(),
        args.runs
    );
    let mut latencies = Vec::new();
    let mut correct = 0;
    let mut fallbacks = 0;
    for (verbatim, expected) in DICTATION {
        let w = words(verbatim);
        let mut last = String::new();
        for _ in 0..args.runs.max(1) {
            let report = clean_segment_report(
                Some(&llm),
                &w,
                &[],
                &CleanOptions::new(CleanMode::Dictation),
            );
            if matches!(report.llm, LlmOutcome::Fallback { .. }) {
                fallbacks += 1;
            }
            if report.llm != LlmOutcome::NotCalled {
                latencies.push(report.llm_time);
            }
            last = apply_edits(&w, &report.edits, &[]).unwrap_or_default();
        }
        let ok = last == *expected;
        correct += usize::from(ok);
        println!(
            "   [{}] {verbatim}\n        → {last}",
            if ok { "OK" } else { "ÉCART" }
        );
        if !ok {
            println!("        attendu : {expected}");
        }
    }
    latencies.sort();
    let responses = llm.take();
    println!(
        "   correct {correct}/{} ; replis verbatim {fallbacks} ; latence LLM p50 {:.0} ms, p90 {:.0} ms, max {:.0} ms (cible < 700 ms) ; {}",
        DICTATION.len(),
        percentile(&latencies, 0.5).as_secs_f64() * 1000.0,
        percentile(&latencies, 0.9).as_secs_f64() * 1000.0,
        latencies.last().copied().unwrap_or_default().as_secs_f64() * 1000.0,
        speed(&responses)
    );

    if args.skip_summary {
        return;
    }
    println!(
        "\n== Mini-résumé map-reduce ({} répliques, 2 blocs)",
        MEETING.len()
    );
    let segments: Vec<Segment> = MEETING
        .iter()
        .enumerate()
        .map(|(i, (speaker, text))| {
            let t0 = i as f64 * 20.0;
            let n = text.split(' ').count() as f64;
            Segment {
                id: i as u64,
                rev: 0,
                state: SegmentState::Final,
                track: Track::System,
                speaker: Some(SpeakerId(*speaker)),
                words: text
                    .split(' ')
                    .enumerate()
                    .map(|(k, t)| {
                        let a = t0 + 18.0 * k as f64 / n;
                        Word::new(t, a, a + 18.0 / n)
                    })
                    .collect(),
                stable_len: 0,
                edits: vec![],
            }
        })
        .collect();
    let speakers = vec![
        Speaker {
            id: SpeakerId(0),
            label: "Speaker 1".into(),
            name: Some("Claire".into()),
            track: None,
        },
        Speaker {
            id: SpeakerId(1),
            label: "Speaker 2".into(),
            name: Some("Karim".into()),
            track: None,
        },
    ];
    // Small blocks to exercise map + reduce on a 4-minute meeting.
    let opts = SummaryOptions {
        chunk_target_s: 120.0,
        chunk_max_s: 150.0,
        ..SummaryOptions::default()
    };
    let started = Instant::now();
    match summarize_segments(&llm, &segments, &speakers, &opts) {
        Ok(out) => {
            let responses = llm.take();
            println!(
                "   {} blocs, {} appels LLM, blocs en échec {:?}, reduce {:?}, durée {:.1} s ; {}",
                out.chunks.len(),
                out.llm_calls,
                out.failed_chunks,
                out.reduce,
                started.elapsed().as_secs_f64(),
                speed(&responses)
            );
            let s = out.summary;
            println!("   Vue d'ensemble : {}", s.overview);
            for p in &s.key_points {
                println!("   • {p}");
            }
            for d in &s.decisions {
                println!("   Décision : {d}");
            }
            for a in &s.actions {
                println!(
                    "   Action : {} (qui : {}, échéance : {}, t = {:?})",
                    a.what,
                    a.owner.as_deref().unwrap_or("?"),
                    a.due.as_deref().unwrap_or("?"),
                    a.t
                );
            }
            for q in &s.open_questions {
                println!("   Question : {q}");
            }
        }
        Err(e) => println!("   échec du résumé : {e}"),
    }
}
