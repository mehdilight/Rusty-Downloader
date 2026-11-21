use std::path::{Path, PathBuf};

/// Where the manager keeps its files.
#[derive(Debug, Clone)]
pub struct Paths {
    /// `settings.json` and `downloads.json`.
    pub config_dir: PathBuf,
    /// Resume state and HLS work folders.
    pub state_dir: PathBuf,
}

impl Paths {
    /// The per-user locations of the platform (e.g. `~/.config/rusty-downloader` on Linux,
    /// `~/Library/Application Support/rusty-downloader` on macOS, `%APPDATA%\rusty-downloader`).
    pub fn for_user() -> Self {
        let config = dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("rusty-downloader");
        let data = dirs::data_local_dir()
            .unwrap_or_else(|| config.clone())
            .join("rusty-downloader");
        Self {
            config_dir: config,
            state_dir: data.join("state"),
        }
    }

    /// Everything under one folder (portable mode, tests).
    pub fn in_dir(dir: &Path) -> Self {
        Self {
            config_dir: dir.to_path_buf(),
            state_dir: dir.join("state"),
        }
    }

    pub fn settings_file(&self) -> PathBuf {
        self.config_dir.join("settings.json")
    }

    pub fn downloads_file(&self) -> PathBuf {
        self.config_dir.join("downloads.json")
    }
}

/// Writes `bytes` to `path` atomically.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(tmp, path)
}
