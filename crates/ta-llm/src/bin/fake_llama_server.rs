//! Fake llama-server for tests and GPU-less development. Accepts the real
//! command line (unknown flags are ignored) and serves, on 127.0.0.1 only:
//! - `GET /health`: 503 "Loading model" during `--fake-load-ms`, then 200;
//! - `GET /v1/models`;
//! - `POST /v1/chat/completions`: a canned answer (`--fake-answer`, default
//!   `{"edits":[]}`), with `usage` and `timings`; checks `--api-key`.
//!
//! Test switches: `--fake-exit-code N` exits right away after printing an
//! error; `--fake-args-out FILE` writes the received arguments, one per line.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::time::{Duration, Instant};

struct Config {
    port: u16,
    api_key: Option<String>,
    alias: String,
    load: Duration,
    answer: String,
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let value = |flag: &str| {
        args.iter()
            .position(|a| a == flag)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    if args.iter().any(|a| a == "--help") {
        println!("fake llama-server\n-lm, --load-mode MODE\n--no-webui\n--n-cpu-moe N");
        return;
    }
    if let Some(path) = value("--fake-args-out") {
        let _ = std::fs::write(path, args.join("\n"));
    }
    if let Some(code) = value("--fake-exit-code").and_then(|c| c.parse().ok()) {
        eprintln!("error: failed to load model (fake)");
        std::process::exit(code);
    }
    let host = value("--host").unwrap_or_else(|| "127.0.0.1".into());
    if host != "127.0.0.1" {
        eprintln!("fake server only binds 127.0.0.1");
        std::process::exit(2);
    }
    let config = Arc::new(Config {
        port: value("--port").and_then(|p| p.parse().ok()).unwrap_or(8080),
        api_key: value("--api-key"),
        alias: value("--alias").unwrap_or_else(|| "local".into()),
        load: Duration::from_millis(
            value("--fake-load-ms")
                .and_then(|v| v.parse().ok())
                .unwrap_or(0),
        ),
        answer: value("--fake-answer").unwrap_or_else(|| r#"{"edits":[]}"#.into()),
    });
    let listener = match TcpListener::bind(("127.0.0.1", config.port)) {
        Ok(l) => l,
        Err(e) => {
            eprintln!(
                "couldn't bind HTTP server socket, hostname: 127.0.0.1, port: {}: {e}",
                config.port
            );
            std::process::exit(1);
        }
    };
    eprintln!(
        "main: server is listening on http://127.0.0.1:{}",
        config.port
    );
    let started = Instant::now();
    for stream in listener.incoming().flatten() {
        let config = config.clone();
        std::thread::spawn(move || {
            let _ = handle(stream, &config, started);
        });
    }
}

fn handle(stream: TcpStream, config: &Config, started: Instant) -> std::io::Result<()> {
    stream.set_nodelay(true)?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut stream = stream;
    loop {
        let mut request_line = String::new();
        if reader.read_line(&mut request_line)? == 0 {
            return Ok(());
        }
        let mut content_length = 0usize;
        let mut auth = None;
        loop {
            let mut line = String::new();
            reader.read_line(&mut line)?;
            let line = line.trim_end();
            if line.is_empty() {
                break;
            }
            if let Some((name, value)) = line.split_once(':') {
                match name.to_ascii_lowercase().as_str() {
                    "content-length" => content_length = value.trim().parse().unwrap_or(0),
                    "authorization" => auth = Some(value.trim().to_string()),
                    _ => {}
                }
            }
        }
        let mut body = vec![0u8; content_length];
        reader.read_exact(&mut body)?;
        let mut parts = request_line.split_whitespace();
        let method = parts.next().unwrap_or_default();
        let path = parts.next().unwrap_or_default();
        let loading = started.elapsed() < config.load;
        let authorized = config
            .api_key
            .as_ref()
            .is_none_or(|k| auth.as_deref() == Some(&format!("Bearer {k}")));

        let (status, json) = match (method, path) {
            ("GET", "/health" | "/v1/health") if loading => (
                "503 Service Unavailable",
                r#"{"error":{"code":503,"message":"Loading model","type":"unavailable_error"}}"#
                    .to_string(),
            ),
            ("GET", "/health" | "/v1/health") => ("200 OK", r#"{"status":"ok"}"#.to_string()),
            _ if !authorized => (
                "401 Unauthorized",
                r#"{"error":{"code":401,"message":"Invalid API Key","type":"authentication_error"}}"#
                    .to_string(),
            ),
            ("GET", "/v1/models") => (
                "200 OK",
                format!(r#"{{"object":"list","data":[{{"id":"{}","object":"model"}}]}}"#, config.alias),
            ),
            ("POST", "/v1/chat/completions") => {
                let content = serde_json::to_string(&config.answer).unwrap_or_default();
                let prompt_n = body.len() / 4;
                (
                    "200 OK",
                    format!(
                        r#"{{"choices":[{{"index":0,"finish_reason":"stop","message":{{"role":"assistant","content":{content}}}}}],"usage":{{"prompt_tokens":{prompt_n},"completion_tokens":8,"total_tokens":{}}},"timings":{{"prompt_n":{prompt_n},"prompt_ms":5.0,"predicted_n":8,"predicted_ms":40.0,"predicted_per_second":200.0}}}}"#,
                        prompt_n + 8
                    ),
                )
            }
            _ => (
                "404 Not Found",
                r#"{"error":{"code":404,"message":"File Not Found","type":"not_found_error"}}"#
                    .to_string(),
            ),
        };
        // One write per response: no Nagle / delayed-ACK stalls.
        let response = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{json}",
            json.len()
        );
        stream.write_all(response.as_bytes())?;
        stream.flush()?;
    }
}
