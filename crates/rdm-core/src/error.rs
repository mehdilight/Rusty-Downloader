use thiserror::Error;

/// Why a download stopped without completing.
#[derive(Debug, Error, Clone)]
pub enum DownloadError {
    #[error("network error: {0}")]
    Network(String),
    #[error("server answered HTTP {0}")]
    HttpStatus(u16),
    #[error("the link has expired or access was refused (HTTP {0})")]
    LinkExpired(u16),
    #[error(
        "the server does not support resuming, and the file has changed or cannot be continued"
    )]
    NoResume,
    #[error("disk error: {0}")]
    Disk(String),
    #[error("invalid response: {0}")]
    InvalidResponse(String),
    #[error("unsupported: {0}")]
    Unsupported(String),
    #[error("{0}")]
    Other(String),
}

impl DownloadError {
    /// Errors that a new connection is unlikely to fix.
    pub fn is_fatal(&self) -> bool {
        match self {
            DownloadError::Disk(_)
            | DownloadError::NoResume
            | DownloadError::Unsupported(_)
            | DownloadError::LinkExpired(_) => true,
            // 408 Request Timeout and 429 Too Many Requests are worth asking again.
            DownloadError::HttpStatus(code) => {
                (400..500).contains(code) && *code != 408 && *code != 429
            }
            _ => false,
        }
    }
}

impl From<std::io::Error> for DownloadError {
    fn from(e: std::io::Error) -> Self {
        DownloadError::Disk(e.to_string())
    }
}

impl From<reqwest::Error> for DownloadError {
    fn from(e: reqwest::Error) -> Self {
        if let Some(status) = e.status() {
            return DownloadError::HttpStatus(status.as_u16());
        }
        DownloadError::Network(e.to_string())
    }
}

/// Maps a non-success status of a download request to an error.
pub fn status_error(status: u16) -> DownloadError {
    match status {
        401 | 403 | 410 => DownloadError::LinkExpired(status),
        _ => DownloadError::HttpStatus(status),
    }
}
