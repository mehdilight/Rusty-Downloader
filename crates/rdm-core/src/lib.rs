//! The download engine of Rusty Downloader, a Rust port of the engine of
//! [Xtreme Download Manager](https://github.com/subhra74/xdm).
//!
//! * [`http`]: a segmented HTTP/HTTPS downloader. A download starts on one connection and keeps
//!   splitting the largest remaining segment in half while it has free connection slots, the way XDM
//!   does, so every connection stays busy until the end. Progress is saved next to the part file and
//!   a paused or interrupted download resumes where it stopped.
//! * [`hls`]: an HLS (m3u8) parser and downloader, with AES-128 decryption.
//! * [`limiter`]: a token-bucket speed limiter that can be shared between downloads.

pub mod client;
pub mod error;
pub mod hls;
pub mod http;
pub mod limiter;
pub mod progress;
pub mod request;
pub mod util;

pub use client::{build_client, ClientOptions};
pub use error::DownloadError;
pub use limiter::SpeedLimiter;
pub use progress::{DownloadStatus, Progress, SegmentProgress};
pub use request::DownloadRequest;
pub use reqwest;
pub use tokio_util::sync::CancellationToken;

/// What a finished `run` of a downloader reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The file is complete and was moved to `path`.
    Completed { path: std::path::PathBuf, size: u64 },
    /// The download was cancelled (paused); its progress is saved and it can resume.
    Paused,
}
