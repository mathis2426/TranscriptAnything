use serde::{Deserialize, Serialize};

use crate::Result;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    System,
    User,
    Assistant,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    pub role: Role,
    pub content: String,
}

impl Message {
    pub fn system(content: impl Into<String>) -> Self {
        Self {
            role: Role::System,
            content: content.into(),
        }
    }
    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: Role::User,
            content: content.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LlmRequest {
    pub messages: Vec<Message>,
    /// JSON Schema the answer must follow (constrained decoding). The caller
    /// still validates the answer: llama.cpp supports only part of JSON Schema.
    pub json_schema: Option<serde_json::Value>,
    pub temperature: f32,
    pub max_tokens: u32,
}

/// Local LLM (llama-server sidecar or a user's OpenAI-compatible endpoint
/// such as Ollama). Must never call a remote service (ADR-012).
pub trait LlmClient: Send + Sync {
    fn model_id(&self) -> String;
    fn complete(&self, req: &LlmRequest) -> Result<String>;

    /// Completes and parses JSON. Callers validate the shape themselves.
    fn complete_json(&self, req: &LlmRequest) -> Result<serde_json::Value> {
        Ok(serde_json::from_str(&self.complete(req)?)?)
    }
}
