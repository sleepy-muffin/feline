//! Errors crossing the UniFFI boundary.

use std::fmt;

/// Everything the streaming shim can fail on. Flattened to a message string, so
/// Kotlin sees `FfiError.<Variant>(message)`.
#[derive(Debug, uniffi::Error)]
#[uniffi(flat_error)]
pub enum FfiError {
    /// The caller handed over malformed tools or tool-round JSON.
    InvalidArguments(String),
    /// The request failed before or while streaming.
    Request(String),
    /// The overall call timeout elapsed before any reply arrived.
    Timeout(String),
}

impl fmt::Display for FfiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FfiError::InvalidArguments(message)
            | FfiError::Request(message)
            | FfiError::Timeout(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for FfiError {}
