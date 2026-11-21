use std::path::PathBuf;

use rdm_core::hls::VariantChoice;
use rdm_core::{DownloadRequest, Progress, SegmentProgress};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum DownloadKind {
    #[default]
    Http,
    Hls {
        variant: VariantChoice,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Status {
    /// Waiting for a free slot.
    #[default]
    Queued,
    Downloading,
    Paused,
    Completed,
    Failed,
}

impl Status {
    pub fn is_active(self) -> bool {
        matches!(self, Status::Queued | Status::Downloading)
    }

    pub fn label(self) -> &'static str {
        match self {
            Status::Queued => "Queued",
            Status::Downloading => "Downloading",
            Status::Paused => "Paused",
            Status::Completed => "Completed",
            Status::Failed => "Failed",
        }
    }
}

/// A download as the manager remembers it between runs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DownloadRecord {
    pub id: String,
    #[serde(default)]
    pub kind: DownloadKind,
    pub request: DownloadRequest,
    /// The name to save as; None until the server names it.
    pub file_name: Option<String>,
    pub folder: PathBuf,
    pub category: Option<String>,
    pub status: Status,
    pub total: Option<u64>,
    pub downloaded: u64,
    pub error: Option<String>,
    /// Unix seconds.
    pub added_at: u64,
    pub completed_at: Option<u64>,
    /// The finished file.
    pub path: Option<PathBuf>,
    #[serde(default)]
    pub resumable: bool,
}

/// What a UI shows for one download: the record merged with its live progress.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DownloadView {
    pub id: String,
    pub kind: DownloadKind,
    pub url: String,
    pub file_name: String,
    pub folder: PathBuf,
    pub category: Option<String>,
    pub status: Status,
    pub total: Option<u64>,
    pub downloaded: u64,
    pub speed: f64,
    pub eta: Option<u64>,
    pub connections: usize,
    pub segments: Vec<SegmentProgress>,
    pub error: Option<String>,
    pub added_at: u64,
    pub completed_at: Option<u64>,
    pub path: Option<PathBuf>,
    pub resumable: bool,
    /// Joining segments or muxing.
    pub assembling: bool,
}

impl DownloadView {
    pub fn fraction(&self) -> Option<f64> {
        if self.status == Status::Completed {
            return Some(1.0);
        }
        self.total
            .filter(|t| *t > 0)
            .map(|t| (self.downloaded as f64 / t as f64).min(1.0))
    }
}

impl DownloadRecord {
    pub fn display_name(&self) -> String {
        self.file_name
            .clone()
            .or_else(|| rdm_core::util::file_name_from_url(&self.request.url))
            .unwrap_or_else(|| self.request.url.clone())
    }

    pub fn view(&self, live: Option<&Progress>) -> DownloadView {
        let mut v = DownloadView {
            id: self.id.clone(),
            kind: self.kind,
            url: self.request.url.clone(),
            file_name: self.display_name(),
            folder: self.folder.clone(),
            category: self.category.clone(),
            status: self.status,
            total: self.total,
            downloaded: self.downloaded,
            speed: 0.0,
            eta: None,
            connections: 0,
            segments: Vec::new(),
            error: self.error.clone(),
            added_at: self.added_at,
            completed_at: self.completed_at,
            path: self.path.clone(),
            resumable: self.resumable,
            assembling: false,
        };
        if let Some(p) = live {
            if let Some(name) = &p.file_name {
                v.file_name = name.clone();
            }
            v.total = p.total.or(v.total);
            if p.status != rdm_core::DownloadStatus::Connecting {
                v.downloaded = p.downloaded;
            }
            v.speed = p.speed;
            v.eta = p.eta;
            v.connections = p.connections;
            v.segments = p.segments.clone();
            v.resumable = p.resumable;
            v.assembling = p.status == rdm_core::DownloadStatus::Assembling;
        }
        v
    }
}

pub fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}
