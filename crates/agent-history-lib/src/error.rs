use std::path::PathBuf;
use thiserror::Error;

#[derive(Error, Debug)]
pub enum HistoryError {
    #[error("Session not found: {0}")]
    SessionNotFound(PathBuf),

    #[error("Destination already exists: {0}")]
    DestinationExists(PathBuf),

    #[error("File is not in projects directory: {0}")]
    NotInProjectsDir(PathBuf),

    #[error("Invalid file path: {0}")]
    InvalidPath(PathBuf),

    #[error("New path cannot be empty")]
    EmptyPath,

    #[error("{0}")]
    InvalidTransfer(String),

    #[error("{0} storage format not recognised: {1}")]
    UnrecognisedStorage(&'static str, String),

    #[error("This session is open in {0}; close it there first")]
    SessionOpen(&'static str),

    #[error("This session is still running in {0}; wait until it is idle")]
    SessionRunning(&'static str),

    #[error("{0} wrote its own copy over the change; quit {0} and try again")]
    OverwrittenBy(&'static str),

    #[error("{0}")]
    Unsupported(String),

    #[error("Semantic search: {0}")]
    Semantic(String),

    #[error("Cancelled")]
    Cancelled,

    #[error(transparent)]
    Io(#[from] std::io::Error),

    #[error(transparent)]
    Json(#[from] serde_json::Error),

    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
}

pub type Result<T> = std::result::Result<T, HistoryError>;
