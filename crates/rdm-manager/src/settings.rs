use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::category::Category;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

/// Everything the user can set. Missing fields take their default, so older settings files load.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Where downloads go when no category claims them.
    pub download_dir: PathBuf,
    /// Downloads running at once; the rest wait in the queue.
    pub max_concurrent: usize,
    /// Connections per download.
    pub max_segments: usize,
    pub max_retries: u32,
    /// Total speed limit in KiB/s, 0 for none.
    pub speed_limit_kib: u64,
    /// e.g. `http://127.0.0.1:8080` or `socks5://127.0.0.1:1080`.
    pub proxy: Option<String>,
    pub insecure_tls: bool,
    pub user_agent: Option<String>,
    pub categories: Vec<Category>,
    /// Start a download as soon as it is added (else it is added paused).
    pub start_immediately: bool,
    /// Listen for the browser extension.
    pub browser_integration: bool,
    pub integration_port: u16,
    /// File types the browser extension hands over (upper-case, no dot).
    pub capture_extensions: Vec<String>,
    /// Media types the extension reports as videos.
    pub video_extensions: Vec<String>,
    pub blocked_hosts: Vec<String>,
    pub ffmpeg_path: Option<PathBuf>,
    pub remux_to_mp4: bool,
    pub theme: Theme,
}

pub fn default_download_dir() -> PathBuf {
    dirs::download_dir()
        .or_else(|| dirs::home_dir().map(|h| h.join("Downloads")))
        .unwrap_or_else(|| PathBuf::from("Downloads"))
}

const CAPTURE_EXTENSIONS: &[&str] = &[
    "3GP", "7Z", "AVI", "BZ2", "DEB", "DOC", "DOCX", "EXE", "ISO", "DMG", "MSI", "PDF", "PPT",
    "PPTX", "RAR", "RPM", "XLS", "XLSX", "TAR", "JAR", "ZIP", "XZ", "PKG", "GZ", "TGZ", "ZST",
    "CAB", "APK", "XAPK", "APPIMAGE", "MSIX", "BIN", "IMG", "EPUB", "ODT", "ODS", "ODP", "MP4",
    "MKV", "WEBM", "MOV", "M4V", "WMV", "FLV", "MP3", "FLAC", "WAV", "AAC", "M4A", "OGG", "OPUS",
];

const VIDEO_EXTENSIONS: &[&str] = &[
    "MP4", "M3U8", "F4M", "WEBM", "OGG", "MP3", "AAC", "FLV", "MKV", "DIVX", "MOV", "MPG", "MPEG",
    "OPUS", "MPD", "M4V", "M4A", "OGV", "OGA", "WAV", "FLAC", "3GP", "AVI", "WMV",
];

impl Default for Settings {
    fn default() -> Self {
        Self::with_download_dir(default_download_dir())
    }
}

impl Settings {
    pub fn with_download_dir(dir: PathBuf) -> Self {
        Self {
            categories: Category::defaults(&dir),
            download_dir: dir,
            max_concurrent: 3,
            max_segments: 8,
            max_retries: 10,
            speed_limit_kib: 0,
            proxy: None,
            insecure_tls: false,
            user_agent: None,
            start_immediately: true,
            browser_integration: true,
            integration_port: 8597,
            capture_extensions: CAPTURE_EXTENSIONS.iter().map(|s| s.to_string()).collect(),
            video_extensions: VIDEO_EXTENSIONS.iter().map(|s| s.to_string()).collect(),
            blocked_hosts: vec![
                "update.microsoft.com".into(),
                "windowsupdate.com".into(),
                "thwawte.com".into(),
            ],
            ffmpeg_path: None,
            remux_to_mp4: true,
            theme: Theme::System,
        }
    }

    /// Fixes values a hand-edited file could break.
    pub fn normalized(mut self) -> Self {
        self.max_concurrent = self.max_concurrent.clamp(1, 32);
        self.max_segments = self.max_segments.clamp(1, 32);
        self
    }

    pub fn load(path: &Path) -> Option<Self> {
        let bytes = std::fs::read(path).ok()?;
        match serde_json::from_slice::<Settings>(&bytes) {
            Ok(s) => Some(s.normalized()),
            Err(e) => {
                tracing::error!(error = %e, "settings file is invalid; using defaults");
                None
            }
        }
    }
}
