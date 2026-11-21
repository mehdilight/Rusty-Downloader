//! The saved progress of a download, written next to nothing the user sees: `<state_dir>/<id>.json`.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::plan::SavedSegment;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SavedState {
    pub version: u32,
    pub file_name: String,
    pub total: Option<u64>,
    pub resumable: bool,
    /// The first response's Last-Modified, sent as If-Range so a changed file is not resumed.
    pub validator: Option<String>,
    pub content_type: Option<String>,
    pub segments: Vec<SavedSegment>,
}

pub const STATE_VERSION: u32 = 1;

pub fn state_path(state_dir: &Path, id: &str) -> PathBuf {
    state_dir.join(format!("{id}.json"))
}

pub async fn load(path: &Path) -> Option<SavedState> {
    let bytes = tokio::fs::read(path).await.ok()?;
    let state: SavedState = serde_json::from_slice(&bytes).ok()?;
    (state.version == STATE_VERSION).then_some(state)
}

/// Writes the state atomically: a crash leaves either the old file or the new one.
pub async fn save(path: &Path, state: &SavedState) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        tokio::fs::create_dir_all(dir).await?;
    }
    let tmp = path.with_extension("json.tmp");
    tokio::fs::write(&tmp, serde_json::to_vec(state)?).await?;
    tokio::fs::rename(&tmp, path).await
}
