use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum DownloadStatus {
    #[default]
    Connecting,
    Downloading,
    /// Joining or post-processing (HLS segments, muxing).
    Assembling,
    Completed,
    Paused,
    Failed,
}

/// One segment of a segmented download, for drawing the segment bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SegmentProgress {
    pub offset: u64,
    pub length: Option<u64>,
    pub downloaded: u64,
    pub active: bool,
}

/// A snapshot of a running download, published a few times a second.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Progress {
    pub status: DownloadStatus,
    /// Final file name, once the server told it.
    pub file_name: Option<String>,
    pub total: Option<u64>,
    pub downloaded: u64,
    /// Bytes per second, smoothed.
    pub speed: f64,
    /// Seconds left at the current speed.
    pub eta: Option<u64>,
    pub resumable: bool,
    pub connections: usize,
    pub segments: Vec<SegmentProgress>,
    pub content_type: Option<String>,
}

impl Progress {
    pub fn fraction(&self) -> Option<f64> {
        self.total
            .filter(|t| *t > 0)
            .map(|t| (self.downloaded as f64 / t as f64).min(1.0))
    }
}

/// Smooths speed over a moving window.
#[derive(Debug)]
pub(crate) struct SpeedMeter {
    last_bytes: u64,
    last_at: std::time::Instant,
    speed: f64,
}

impl SpeedMeter {
    pub fn new(bytes: u64) -> Self {
        Self {
            last_bytes: bytes,
            last_at: std::time::Instant::now(),
            speed: 0.0,
        }
    }

    /// Feeds the current byte count; returns the smoothed speed.
    pub fn update(&mut self, bytes: u64) -> f64 {
        let now = std::time::Instant::now();
        let dt = now.duration_since(self.last_at).as_secs_f64();
        if dt >= 0.5 {
            let instant = bytes.saturating_sub(self.last_bytes) as f64 / dt;
            self.speed = if self.speed == 0.0 {
                instant
            } else {
                self.speed * 0.7 + instant * 0.3
            };
            self.last_bytes = bytes;
            self.last_at = now;
        }
        self.speed
    }

    pub fn eta(&self, remaining: Option<u64>) -> Option<u64> {
        remaining
            .filter(|_| self.speed > 1.0)
            .map(|r| (r as f64 / self.speed).ceil() as u64)
    }
}
