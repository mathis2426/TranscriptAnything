//! OpenAiCompatClient against scripted HTTP servers on 127.0.0.1 (no
//! network beyond loopback).

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use serde_json::{Value, json};
use ta_core::llm::{LlmClient, LlmRequest, Message};
use ta_llm::{ClientConfig, OpenAiCompatClient};

/// Serves one connection with `response` and returns the raw request.
fn one_shot(response: String) -> (u16, JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut head = String::new();
        let mut len = 0;
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                len = v.trim().parse().unwrap();
            }
            head.push_str(&line);
            if line == "\r\n" {
                break;
            }
        }
        let mut body = vec![0; len];
        reader.read_exact(&mut body).unwrap();
        let mut stream = stream;
        stream.write_all(response.as_bytes()).unwrap();
        stream.flush().unwrap();
        head + &String::from_utf8(body).unwrap()
    });
    (port, handle)
}

fn http(status: &str, body: &str, extra: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{extra}\r\n{body}",
        body.len()
    )
}

fn request() -> LlmRequest {
    LlmRequest {
        messages: vec![Message::system("sys"), Message::user("[0]euh [1]bonjour")],
        json_schema: Some(json!({"type": "object", "properties": {"edits": {"type": "array"}}})),
        temperature: 0.0,
        max_tokens: 32,
    }
}

fn client(port: u16, timeout: Duration) -> OpenAiCompatClient {
    let mut config = ClientConfig::new(format!("http://127.0.0.1:{port}/v1"), "qwen3.5:4b");
    config.api_key = Some("secret".into());
    config.request_timeout = timeout;
    OpenAiCompatClient::new(config).unwrap()
}

#[test]
fn sends_schema_and_key_and_parses_the_answer() {
    let answer = json!({
        "choices": [{"message": {"role": "assistant", "content": "{\"edits\":[]}"}, "finish_reason": "stop"}],
        "usage": {"prompt_tokens": 20, "completion_tokens": 5}
    })
    .to_string();
    let (port, server) = one_shot(http("200 OK", &answer, ""));
    let c = client(port, Duration::from_secs(5));
    let v = c.complete_json(&request()).unwrap();
    assert_eq!(v["edits"], json!([]));
    let raw = server.join().unwrap();
    assert!(raw.starts_with("POST /v1/chat/completions HTTP/1.1"));
    assert!(
        raw.contains("authorization: Bearer secret")
            || raw.contains("Authorization: Bearer secret")
    );
    let body: Value = serde_json::from_str(&raw[raw.find("\r\n\r\n").unwrap() + 4..]).unwrap();
    assert_eq!(body["model"], "qwen3.5:4b");
    assert_eq!(body["response_format"]["type"], "json_schema");
    assert_eq!(
        body["response_format"]["json_schema"]["schema"]["properties"]["edits"]["type"],
        "array"
    );
    assert_eq!(body["temperature"], 0.0);
}

#[test]
fn http_errors_are_reported_with_the_server_message() {
    let (port, _server) = one_shot(http(
        "500 Internal Server Error",
        r#"{"error":{"code":500,"message":"failed to parse grammar"}}"#,
        "",
    ));
    let err = client(port, Duration::from_secs(5))
        .complete(&request())
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("HTTP 500") && err.contains("failed to parse grammar"),
        "{err}"
    );
}

#[test]
fn redirects_to_a_remote_host_are_not_followed() {
    let (port, _server) = one_shot(http(
        "302 Found",
        "",
        "Location: http://203.0.113.10/v1/chat/completions\r\n",
    ));
    let err = client(port, Duration::from_secs(5))
        .complete(&request())
        .unwrap_err()
        .to_string();
    assert!(err.contains("HTTP 302"), "{err}");
}

#[test]
fn slow_server_times_out() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let _hold = thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        thread::sleep(Duration::from_secs(3));
        drop(stream);
    });
    let err = client(port, Duration::from_millis(300))
        .complete(&request())
        .unwrap_err()
        .to_string();
    assert!(err.contains("timed out"), "{err}");
}

#[test]
fn unreachable_server_gives_a_clear_error() {
    let port = {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let err = client(port, Duration::from_secs(2))
        .complete(&request())
        .unwrap_err()
        .to_string();
    // Linux/macOS refuse the connection at once; Windows retries the SYN on a
    // closed port until the budget runs out, which surfaces as a timeout.
    assert!(
        err.contains("cannot reach the local LLM") || (cfg!(windows) && err.contains("timed out")),
        "{err}"
    );
}

#[test]
fn health_reports_loading_then_ready() {
    let (port, _s) = one_shot(http(
        "503 Service Unavailable",
        r#"{"error":{"code":503,"message":"Loading model"}}"#,
        "",
    ));
    assert_eq!(
        client(port, Duration::from_secs(2)).health().unwrap(),
        ta_llm::Health::Loading
    );
    let (port, _s) = one_shot(http("200 OK", r#"{"status":"ok"}"#, ""));
    assert_eq!(
        client(port, Duration::from_secs(2)).health().unwrap(),
        ta_llm::Health::Ready
    );
}
