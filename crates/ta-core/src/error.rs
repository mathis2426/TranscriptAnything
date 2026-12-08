use thiserror::Error;

/// Error type shared by all engine contracts.
#[derive(Debug, Error)]
pub enum Error {
    #[error("audio error: {0}")]
    Audio(String),
    #[error("model not available: {0}")]
    ModelUnavailable(String),
    #[error("inference failed: {0}")]
    Inference(String),
    #[error("invalid edit: {0}")]
    InvalidEdit(String),
    #[error("unsupported: {0}")]
    Unsupported(String),
    #[error("cancelled")]
    Cancelled,
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("serialization: {0}")]
    Serde(#[from] serde_json::Error),
}

pub type Result<T> = std::result::Result<T, Error>;
