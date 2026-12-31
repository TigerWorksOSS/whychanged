pub mod cli;
pub mod comparison;
pub mod diagnostics;
pub mod execution;
mod key_store;
pub mod platform;
pub mod privacy;
pub mod project;
mod recording_status;
pub mod shell;
pub mod snapshot;
pub mod storage;
mod style;
mod tui;
mod update;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum WhyChangedError {
    #[error("{0}")]
    Message(String),
    #[error("fingerprint key unavailable: {0}")]
    Key(&'static str),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("database error: {0}")]
    Database(#[from] rusqlite::Error),
    #[error("serialization error: {0}")]
    Json(#[from] serde_json::Error),
}

pub type Result<T> = std::result::Result<T, WhyChangedError>;
