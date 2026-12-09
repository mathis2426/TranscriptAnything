//! LlamaServer life cycle with the fake llama-server binary (loopback only).

use std::net::TcpStream;
use std::path::PathBuf;
use std::time::Duration;

use ta_core::llm::{LlmClient, LlmRequest, Message};
use ta_core::transcript::Word;
use ta_llm::{CleanMode, LlamaServer, LlamaServerConfig, MoeOffload, Placement, clean_segment};

const FAKE: &str = env!("CARGO_BIN_EXE_ta-fake-llama-server");

fn model_file(name: &str) -> PathBuf {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    std::fs::write(&path, b"GGUF fake").unwrap();
    path
}

fn config(name: &str, extra: &[&str]) -> LlamaServerConfig {
    let mut cfg = LlamaServerConfig::new(FAKE, model_file(name), Placement::Gpu);
    cfg.extra_args = extra.iter().map(Into::into).collect();
    cfg.startup_timeout = Duration::from_secs(10);
    cfg
}

fn port_open(port: u16) -> bool {
    TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_millis(200)).is_ok()
}

#[test]
fn starts_waits_for_health_serves_and_stops() {
    let args_out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("fake-args.txt");
    let mut cfg = config(
        "lifecycle.gguf",
        &[
            "--fake-load-ms",
            "300",
            "--fake-args-out",
            args_out.to_str().unwrap(),
        ],
    );
    cfg.moe = MoeOffload::FirstLayers(12);
    let mut server = LlamaServer::start(&cfg).unwrap();
    // The fake answers 503 for 300 ms: start() waited for the model.
    assert!(server.startup_time() >= Duration::from_millis(250));
    assert!(server.is_running());
    let port = server.port();
    assert!(port_open(port));

    // The CLI dialect was detected from --help and the plan applied.
    let args = std::fs::read_to_string(&args_out).unwrap();
    let args: Vec<&str> = args.lines().collect();
    for pair in [
        ["--host", "127.0.0.1"],
        ["-ngl", "999"],
        ["--n-cpu-moe", "12"],
    ] {
        assert!(args.windows(2).any(|w| w == pair), "{pair:?} in {args:?}");
    }
    assert!(args.contains(&"--no-webui"));
    assert!(args.contains(&"--api-key"));

    let client = server.client().unwrap();
    assert_eq!(client.list_models().unwrap(), vec!["local".to_string()]);
    let resp = client
        .chat(&LlmRequest {
            messages: vec![Message::user("hello")],
            json_schema: None,
            temperature: 0.0,
            max_tokens: 8,
        })
        .unwrap();
    assert_eq!(resp.content, r#"{"edits":[]}"#);
    assert_eq!(resp.tokens_per_second(), Some(200.0));

    // End to end: the cleaning pass through the real HTTP client.
    let words: Vec<Word> = "euh on se voit demain"
        .split(' ')
        .enumerate()
        .map(|(i, t)| Word::new(t, i as f64 * 0.3, i as f64 * 0.3 + 0.25))
        .collect();
    let edits = clean_segment(&client, &words, &[], CleanMode::Dictation);
    assert_eq!(edits.len(), 1, "only the filler rule edit");

    server.shutdown(Duration::from_secs(2));
    assert!(!server.is_running());
    assert!(!port_open(port));
    assert!(
        client
            .complete(&LlmRequest {
                messages: vec![Message::user("x")],
                json_schema: None,
                temperature: 0.0,
                max_tokens: 1,
            })
            .is_err()
    );
}

#[test]
fn requests_without_the_api_key_are_refused() {
    let server = LlamaServer::start(&config("auth.gguf", &[])).unwrap();
    let mut cfg = ta_llm::ClientConfig::new(server.base_url(), "local");
    cfg.api_key = None;
    let anonymous = ta_llm::OpenAiCompatClient::new(cfg).unwrap();
    let err = anonymous.list_models().unwrap_err().to_string();
    assert!(err.contains("401"), "{err}");
}

#[test]
fn drop_kills_the_server() {
    let server = LlamaServer::start(&config("drop.gguf", &[])).unwrap();
    let port = server.port();
    assert!(port_open(port));
    drop(server);
    assert!(!port_open(port));
}

#[test]
fn server_outlives_the_thread_that_started_it() {
    // PR_SET_PDEATHSIG follows the spawning thread: the keeper thread must
    // keep the server alive after a short-lived worker thread exits.
    let mut server =
        std::thread::spawn(|| LlamaServer::start(&config("thread.gguf", &[])).unwrap())
            .join()
            .unwrap();
    std::thread::sleep(Duration::from_millis(300));
    assert!(server.is_running());
    assert!(port_open(server.port()));
}

#[test]
fn startup_failure_reports_the_log() {
    let err = LlamaServer::start(&config("fail.gguf", &["--fake-exit-code", "3"]))
        .unwrap_err()
        .to_string();
    assert!(err.contains("exited during startup"), "{err}");
    assert!(err.contains("failed to load model"), "{err}");
}

#[test]
fn startup_timeout_kills_the_server() {
    let mut cfg = config("slow.gguf", &["--fake-load-ms", "60000"]);
    cfg.startup_timeout = Duration::from_millis(500);
    let err = LlamaServer::start(&cfg).unwrap_err().to_string();
    assert!(err.contains("not ready after"), "{err}");
}

#[test]
fn fixed_port_already_taken_fails() {
    let busy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut cfg = config("busy.gguf", &[]);
    cfg.port = Some(busy.local_addr().unwrap().port());
    let err = LlamaServer::start(&cfg).unwrap_err().to_string();
    assert!(err.contains("bind"), "{err}");
}

/// Helper run in a child test process by `app_crash_kills_the_server`:
/// starts a server, writes its port, then aborts like a crashing app.
#[test]
fn crash_helper() {
    let Ok(port_file) = std::env::var("TA_LLM_CRASH_HELPER_PORT_FILE") else {
        return;
    };
    let server = LlamaServer::start(&config("crash.gguf", &[])).unwrap();
    std::fs::write(port_file, server.port().to_string()).unwrap();
    std::process::abort();
}

#[cfg(any(windows, target_os = "linux"))]
#[test]
fn app_crash_kills_the_server() {
    let port_file = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("crash-port.txt");
    let _ = std::fs::remove_file(&port_file);
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "crash_helper",
            "--nocapture",
            "--test-threads",
            "1",
        ])
        .env("TA_LLM_CRASH_HELPER_PORT_FILE", &port_file)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap();
    assert!(!status.success(), "the helper must abort");
    let port: u16 = std::fs::read_to_string(&port_file)
        .unwrap()
        .parse()
        .unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while port_open(port) {
        assert!(
            std::time::Instant::now() < deadline,
            "llama-server survived the crash of the app"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// A map-reduce summary through the real HTTP client and the fake server:
/// every answer is the same block analysis, so the reduce answer is invalid
/// and the deterministic merge is used.
#[test]
fn summary_through_the_fake_server() {
    use ta_core::audio::Track;
    use ta_core::cancel::CancelToken;
    use ta_core::transcript::{Segment, SegmentState};
    use ta_llm::summary::ReduceOutcome;
    use ta_llm::{SummaryOptions, SummaryProgress, summarize_segments_with};

    let answer = r#"{"topics":["Budget"],"decisions":[],"actions":[{"what":"Envoyer le devis","owner":"","due":"","at":"00:10"}],"open_questions":[],"partial_summary":"On parle du budget."}"#;
    let server = LlamaServer::start(&config("summary.gguf", &["--fake-answer", answer])).unwrap();
    let llm = server.client().unwrap();
    let segments: Vec<Segment> = (0..40u32)
        .map(|i| {
            let t0 = f64::from(i) * 30.0;
            Segment {
                id: u64::from(i),
                rev: 0,
                state: SegmentState::Final,
                track: Track::File,
                speaker: None,
                words: vec![Word::new("budget", t0, t0 + 20.0)],
                stable_len: 1,
                edits: Vec::new(),
            }
        })
        .collect();
    let opts = SummaryOptions {
        chunk_target_s: 600.0,
        chunk_max_s: 720.0,
        ..SummaryOptions::default()
    };
    let mut progress = Vec::new();
    let out = summarize_segments_with(
        &llm,
        &segments,
        &[],
        &opts,
        &mut |p| progress.push(p),
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(out.chunks.len(), 2);
    assert_eq!(progress.last(), Some(&SummaryProgress::Reduce { count: 2 }));
    assert!(matches!(out.reduce, ReduceOutcome::Fallback { .. }));
    let s = &out.summary;
    assert_eq!(s.overview, "On parle du budget. On parle du budget.");
    assert_eq!(s.actions.len(), 1);
    assert_eq!(s.actions[0].t, Some(10.0));
    assert_eq!(s.sections.len(), 2);
    assert_eq!(s.sections[1].t0, 630.0);
}
