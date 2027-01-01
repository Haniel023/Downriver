use std::time::Duration;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("network error: {0}")]
    Network(#[from] reqwest::Error),
    #[error("server answered with status {status}")]
    Status {
        status: u16,
        retry_after: Option<Duration>,
    },
    #[error("the connection closed before all data arrived")]
    Truncated,
    #[error("the file on the server changed, so the download must start again")]
    RemoteChanged,
    #[error("checksum mismatch: expected {expected}, got {actual}")]
    ChecksumMismatch { expected: String, actual: String },
    #[error("the link leads to a different file")]
    DifferentFile,
    #[error("this file is already being downloaded")]
    Busy,
    #[error("disk error: {0}")]
    Io(#[from] std::io::Error),
    /// Something about a video Downriver can't deal with, said in full.
    #[error("{0}")]
    Unsupported(String),
    #[error("cancelled")]
    Cancelled,
}

impl Error {
    /// Worth retrying on the same connection slot.
    pub fn is_transient(&self) -> bool {
        match self {
            Error::Network(e) => !e.is_builder() && !e.is_redirect(),
            Error::Truncated => true,
            Error::Status { status, .. } => matches!(status, 408 | 425 | 429 | 500 | 502..=504),
            _ => false,
        }
    }

    /// Statuses servers use to refuse extra connections.
    pub fn is_connection_limit(&self) -> bool {
        matches!(
            self,
            Error::Status {
                status: 403 | 429 | 503,
                ..
            }
        )
    }

    pub fn retry_after(&self) -> Option<Duration> {
        match self {
            Error::Status { retry_after, .. } => *retry_after,
            _ => None,
        }
    }
}
