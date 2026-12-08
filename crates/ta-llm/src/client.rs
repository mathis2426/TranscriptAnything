//! Blocking client for an OpenAI-compatible chat endpoint: the llama-server
//! sidecar (`/v1/chat/completions`) or a user's Ollama (`/v1`).
//!
//! The HTTP agent never uses a proxy from the environment, never follows
//! redirects (a local server cannot bounce us to a remote host) and has no
//! TLS stack.

use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{Value, json};
use ta_core::llm::{LlmClient, LlmRequest, Role};
use ta_core::{Error, Result};
use ureq::Agent;

use crate::endpoint::{Endpoint, EndpointPolicy, check_endpoint};

/// Configuration of an [`OpenAiCompatClient`].
#[derive(Debug, Clone)]
pub struct ClientConfig {
    /// Base URL including the `/v1` prefix, e.g. `http://127.0.0.1:8080/v1`.
    pub base_url: String,
    /// Model name sent in requests. llama-server serves a single model and
    /// ignores it; Ollama needs the model tag (e.g. `qwen3.5:4b`).
    pub model: String,
    /// Bearer token (llama-server `--api-key`).
    pub api_key: Option<String>,
    pub policy: EndpointPolicy,
    pub connect_timeout: Duration,
    /// Whole request budget, generation included.
    pub request_timeout: Duration,
    /// Sends `chat_template_kwargs: {"enable_thinking": false}` so reasoning
    /// models (Qwen3.x) answer directly. Ignored by templates without it.
    pub disable_thinking: bool,
}

impl ClientConfig {
    pub fn new(base_url: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into(),
            model: model.into(),
            api_key: None,
            policy: EndpointPolicy::LoopbackOnly,
            connect_timeout: Duration::from_secs(2),
            request_timeout: Duration::from_secs(120),
            disable_thinking: true,
        }
    }
}

/// Token counts reported by the server.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
pub struct Usage {
    #[serde(default)]
    pub prompt_tokens: u32,
    #[serde(default)]
    pub completion_tokens: u32,
}

/// llama-server specific `timings` block (absent with Ollama).
#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
pub struct Timings {
    #[serde(default)]
    pub prompt_n: u32,
    #[serde(default)]
    pub prompt_ms: f64,
    #[serde(default)]
    pub predicted_n: u32,
    #[serde(default)]
    pub predicted_ms: f64,
    #[serde(default)]
    pub predicted_per_second: f64,
    #[serde(default)]
    pub prompt_per_second: f64,
}

/// A completed chat request.
#[derive(Debug, Clone, PartialEq)]
pub struct ChatResponse {
    pub content: String,
    pub finish_reason: Option<String>,
    pub usage: Option<Usage>,
    pub timings: Option<Timings>,
    /// Wall-clock time of the HTTP request.
    pub elapsed: Duration,
}

impl ChatResponse {
    /// Generation speed: server timings when available, else completion
    /// tokens over wall-clock time.
    pub fn tokens_per_second(&self) -> Option<f64> {
        if let Some(t) = self.timings.filter(|t| t.predicted_per_second > 0.0) {
            return Some(t.predicted_per_second);
        }
        let usage = self.usage?;
        let secs = self.elapsed.as_secs_f64();
        (usage.completion_tokens > 0 && secs > 0.0)
            .then(|| f64::from(usage.completion_tokens) / secs)
    }
}

/// Result of `GET /health` on a llama-server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Health {
    Ready,
    /// HTTP 503: the model is still loading.
    Loading,
}

/// [`LlmClient`] for an OpenAI-compatible endpoint restricted by
/// [`EndpointPolicy`].
pub struct OpenAiCompatClient {
    config: ClientConfig,
    endpoint: Endpoint,
    agent: Agent,
}

impl std::fmt::Debug for OpenAiCompatClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpenAiCompatClient")
            .field("base_url", &self.endpoint.base_url)
            .field("model", &self.config.model)
            .finish_non_exhaustive()
    }
}

fn build_agent(connect: Duration, global: Duration) -> Agent {
    Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_connect(Some(connect))
        .timeout_global(Some(global))
        .user_agent("ta-llm")
        .build()
        .into()
}

impl OpenAiCompatClient {
    /// Validates the endpoint against the policy (ADR-012). No request is
    /// sent here.
    pub fn new(config: ClientConfig) -> Result<Self> {
        let endpoint = check_endpoint(&config.base_url, config.policy)?;
        let agent = build_agent(config.connect_timeout, config.request_timeout);
        Ok(Self {
            config,
            endpoint,
            agent,
        })
    }

    pub fn config(&self) -> &ClientConfig {
        &self.config
    }

    pub fn base_url(&self) -> &str {
        &self.endpoint.base_url
    }

    /// Builds the JSON body of a chat request (pure, exposed for tests).
    pub fn request_body(&self, req: &LlmRequest) -> Value {
        let messages: Vec<Value> = req
            .messages
            .iter()
            .map(|m| {
                let role = match m.role {
                    Role::System => "system",
                    Role::User => "user",
                    Role::Assistant => "assistant",
                };
                json!({ "role": role, "content": m.content })
            })
            .collect();
        let mut body = json!({
            "model": self.config.model,
            "messages": messages,
            "temperature": req.temperature,
            "max_tokens": req.max_tokens,
            "stream": false,
        });
        if let Some(schema) = &req.json_schema {
            body["response_format"] = json!({
                "type": "json_schema",
                "json_schema": { "name": "answer", "strict": true, "schema": schema },
            });
        }
        if self.config.disable_thinking {
            body["chat_template_kwargs"] = json!({ "enable_thinking": false });
        }
        body
    }

    /// Sends a chat completion and returns the full response.
    pub fn chat(&self, req: &LlmRequest) -> Result<ChatResponse> {
        let url = format!("{}/chat/completions", self.endpoint.base_url);
        let body = serde_json::to_string(&self.request_body(req))?;
        let start = Instant::now();
        let mut request = self
            .agent
            .post(&url)
            .header("Content-Type", "application/json");
        if let Some(key) = &self.config.api_key {
            request = request.header("Authorization", format!("Bearer {key}"));
        }
        let mut resp = request
            .send(body)
            .map_err(|e| transport_error(&url, &e, self.config.request_timeout))?;
        let status = resp.status();
        let text = resp
            .body_mut()
            .read_to_string()
            .map_err(|e| transport_error(&url, &e, self.config.request_timeout))?;
        let elapsed = start.elapsed();
        if !status.is_success() {
            return Err(Error::Inference(format!(
                "LLM endpoint {url} returned HTTP {}: {}",
                status.as_u16(),
                server_error_message(&text)
            )));
        }
        parse_chat_response(&text, elapsed)
    }

    /// `GET /health` on the server origin (llama-server). Ollama has no such
    /// route; use [`Self::list_models`] instead.
    pub fn health(&self) -> Result<Health> {
        check_health(&self.agent, &self.endpoint.origin)
    }

    /// `GET /v1/models`: ids of the models the endpoint serves.
    pub fn list_models(&self) -> Result<Vec<String>> {
        let url = format!("{}/models", self.endpoint.base_url);
        let mut request = self.agent.get(&url);
        if let Some(key) = &self.config.api_key {
            request = request.header("Authorization", format!("Bearer {key}"));
        }
        let mut resp = request
            .call()
            .map_err(|e| transport_error(&url, &e, self.config.request_timeout))?;
        let status = resp.status();
        let text = resp
            .body_mut()
            .read_to_string()
            .map_err(|e| transport_error(&url, &e, self.config.request_timeout))?;
        if !status.is_success() {
            return Err(Error::Inference(format!(
                "LLM endpoint {url} returned HTTP {}: {}",
                status.as_u16(),
                server_error_message(&text)
            )));
        }
        let v: Value = serde_json::from_str(&text)?;
        Ok(v["data"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|m| m["id"].as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default())
    }
}

impl LlmClient for OpenAiCompatClient {
    fn model_id(&self) -> String {
        self.config.model.clone()
    }

    fn complete(&self, req: &LlmRequest) -> Result<String> {
        Ok(self.chat(req)?.content)
    }

    fn complete_json(&self, req: &LlmRequest) -> Result<Value> {
        extract_json(&self.complete(req)?)
    }
}

/// `GET {origin}/health` with a short timeout, used while the sidecar starts.
pub(crate) fn check_health(agent: &Agent, origin: &str) -> Result<Health> {
    let url = format!("{origin}/health");
    let mut resp = agent
        .get(&url)
        .call()
        .map_err(|e| transport_error(&url, &e, Duration::ZERO))?;
    match resp.status().as_u16() {
        200 => Ok(Health::Ready),
        503 => Ok(Health::Loading),
        code => {
            let text = resp.body_mut().read_to_string().unwrap_or_default();
            Err(Error::Inference(format!(
                "{url} returned HTTP {code}: {}",
                server_error_message(&text)
            )))
        }
    }
}

pub(crate) fn health_agent() -> Agent {
    build_agent(Duration::from_millis(500), Duration::from_secs(2))
}

fn transport_error(url: &str, e: &ureq::Error, budget: Duration) -> Error {
    match e {
        ureq::Error::Timeout(_) => Error::Inference(format!(
            "LLM request to {url} timed out (budget {:.0} s)",
            budget.as_secs_f64()
        )),
        ureq::Error::ConnectionFailed | ureq::Error::Io(_) => Error::Inference(format!(
            "cannot reach the local LLM at {url} ({e}); is llama-server or Ollama running?"
        )),
        other => Error::Inference(format!("LLM request to {url} failed: {other}")),
    }
}

/// Extracts `error.message` from an OpenAI-style error body.
fn server_error_message(text: &str) -> String {
    serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|v| {
            v["error"]["message"]
                .as_str()
                .or_else(|| v["error"].as_str())
                .map(str::to_string)
        })
        .unwrap_or_else(|| text.chars().take(300).collect())
}

fn parse_chat_response(text: &str, elapsed: Duration) -> Result<ChatResponse> {
    let v: Value = serde_json::from_str(text)
        .map_err(|e| Error::Inference(format!("LLM endpoint sent invalid JSON: {e}")))?;
    let choice = &v["choices"][0];
    let content = choice["message"]["content"].as_str().unwrap_or_default();
    if content.trim().is_empty() {
        let reasoning = choice["message"]["reasoning_content"]
            .as_str()
            .is_some_and(|r| !r.is_empty());
        return Err(Error::Inference(if reasoning {
            "the model only produced reasoning; disable thinking for this model".into()
        } else {
            "the LLM returned an empty answer".into()
        }));
    }
    Ok(ChatResponse {
        content: content.to_string(),
        finish_reason: choice["finish_reason"].as_str().map(str::to_string),
        usage: serde_json::from_value(v["usage"].clone()).ok(),
        timings: serde_json::from_value(v["timings"].clone()).ok(),
        elapsed,
    })
}

/// Parses a JSON object out of a model answer, tolerating Markdown code
/// fences or text around it (endpoints without constrained decoding).
pub fn extract_json(answer: &str) -> Result<Value> {
    let trimmed = answer.trim();
    if let Ok(v) = serde_json::from_str(trimmed) {
        return Ok(v);
    }
    match (trimmed.find('{'), trimmed.rfind('}')) {
        (Some(a), Some(b)) if a < b => Ok(serde_json::from_str(&trimmed[a..=b])?),
        _ => Err(Error::Inference(format!(
            "the LLM answer is not JSON: {:?}",
            trimmed.chars().take(120).collect::<String>()
        ))),
    }
}

#[cfg(test)]
mod tests {
    use ta_core::llm::Message;

    use super::*;

    fn client() -> OpenAiCompatClient {
        OpenAiCompatClient::new(ClientConfig::new("http://127.0.0.1:9/v1", "local")).unwrap()
    }

    #[test]
    fn body_carries_the_json_schema_and_disables_thinking() {
        let req = LlmRequest {
            messages: vec![Message::system("sys"), Message::user("hi")],
            json_schema: Some(json!({"type": "object"})),
            temperature: 0.0,
            max_tokens: 64,
        };
        let body = client().request_body(&req);
        assert_eq!(body["messages"][0]["role"], "system");
        assert_eq!(body["messages"][1]["content"], "hi");
        assert_eq!(body["response_format"]["type"], "json_schema");
        assert_eq!(
            body["response_format"]["json_schema"]["schema"]["type"],
            "object"
        );
        assert_eq!(body["max_tokens"], 64);
        assert_eq!(body["stream"], false);
        assert_eq!(body["chat_template_kwargs"]["enable_thinking"], false);
    }

    #[test]
    fn body_without_schema_has_no_response_format() {
        let req = LlmRequest {
            messages: vec![Message::user("hi")],
            json_schema: None,
            temperature: 0.2,
            max_tokens: 8,
        };
        assert!(client().request_body(&req).get("response_format").is_none());
    }

    #[test]
    fn remote_endpoint_is_refused_at_construction() {
        let err = OpenAiCompatClient::new(ClientConfig::new("http://203.0.113.7:8080/v1", "m"))
            .unwrap_err();
        assert!(err.to_string().contains("ADR-012"));
    }

    #[test]
    fn parses_llama_server_response_with_timings() {
        let text = r#"{"choices":[{"message":{"role":"assistant","content":"{\"edits\":[]}"},"finish_reason":"stop"}],
            "usage":{"prompt_tokens":120,"completion_tokens":6,"total_tokens":126},
            "timings":{"prompt_n":120,"prompt_ms":40.0,"predicted_n":6,"predicted_ms":60.0,"predicted_per_second":100.0}}"#;
        let r = parse_chat_response(text, Duration::from_millis(110)).unwrap();
        assert_eq!(r.content, r#"{"edits":[]}"#);
        assert_eq!(r.finish_reason.as_deref(), Some("stop"));
        assert_eq!(r.usage.unwrap().completion_tokens, 6);
        assert_eq!(r.tokens_per_second(), Some(100.0));
    }

    #[test]
    fn tokens_per_second_falls_back_to_wall_clock() {
        let text = r#"{"choices":[{"message":{"content":"ok"}}],"usage":{"prompt_tokens":3,"completion_tokens":10}}"#;
        let r = parse_chat_response(text, Duration::from_secs(2)).unwrap();
        assert_eq!(r.tokens_per_second(), Some(5.0));
    }

    #[test]
    fn empty_or_reasoning_only_answers_are_errors() {
        let text = r#"{"choices":[{"message":{"content":"","reasoning_content":"hmm"}}]}"#;
        let err = parse_chat_response(text, Duration::ZERO).unwrap_err();
        assert!(err.to_string().contains("reasoning"));
    }

    #[test]
    fn extract_json_tolerates_fences() {
        assert_eq!(extract_json("{\"a\":1}").unwrap()["a"], 1);
        assert_eq!(extract_json("```json\n{\"a\": 2}\n```").unwrap()["a"], 2);
        assert!(extract_json("pas de json").is_err());
    }

    #[test]
    fn server_error_message_reads_openai_errors() {
        assert_eq!(
            server_error_message(r#"{"error":{"code":503,"message":"Loading model"}}"#),
            "Loading model"
        );
        assert_eq!(server_error_message("plain"), "plain");
    }
}
