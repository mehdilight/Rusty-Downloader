//! Segmented HTTP downloads.

mod engine;
pub mod plan;
mod state;
mod worker;

pub use engine::{HttpDownload, HttpOptions};
pub use state::SavedState;
