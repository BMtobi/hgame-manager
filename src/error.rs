//! Typed error definitions for the HGame Cheat core library.

use thiserror::Error;

#[derive(Debug, Error)]
pub enum CheatError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("JSON parse error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("Image error: {0}")]
    Image(#[from] image::ImageError),

    #[error("Save format error: {0}")]
    SaveFormat(String),

    #[error("Ruby Marshal error: {0}")]
    Marshal(String),

    #[error("AMF3 / SOL format error: {0}")]
    Amf3(String),

    #[error("Process memory error: {0}")]
    Memory(String),

    #[error("Network / URL error: {0}")]
    Network(String),

    #[error("Not found: {0}")]
    NotFound(String),

    #[error("{0}")]
    Other(String),
}

pub type CheatResult<T> = Result<T, CheatError>;
