//! Error types for `iskele-core` and workspace contracts.

use std::path::PathBuf;
use thiserror::Error;

/// Convenience result alias used across `iskele` crates.
pub type Result<T> = std::result::Result<T, IskeleError>;

/// Unified error type for configuration, desktop, widget, and X11 operations.
#[derive(Debug, Error)]
pub enum IskeleError {
    /// I/O failure while reading or writing files.
    #[error("I/O error at {path:?}: {source}")]
    Io {
        path: Option<PathBuf>,
        #[source]
        source: std::io::Error,
    },

    /// Configuration TOML parse failure.
    #[error("failed to parse TOML configuration: {0}")]
    ConfigParse(#[from] toml::de::Error),

    /// Configuration TOML serialization failure.
    #[error("failed to serialize TOML configuration: {0}")]
    ConfigSerialize(#[from] toml::ser::Error),

    /// JSON serialization or deserialization failure.
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    /// Requested resource or item was not found.
    #[error("not found: {0}")]
    NotFound(String),

    /// Backend or platform operation failed.
    #[error("platform error: {0}")]
    Platform(String),

    /// Widget provider or action error.
    #[error("widget error: {0}")]
    Widget(String),

    /// Theme definition error.
    #[error("theme error: {0}")]
    Theme(String),
}
