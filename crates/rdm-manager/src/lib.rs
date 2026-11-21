//! The download manager of Rusty Downloader: a persistent list of downloads, a queue that runs a
//! few at a time, categories that pick the folder, and the user's settings.

pub mod category;
mod manager;
pub mod paths;
pub mod record;
pub mod settings;

pub use category::Category;
pub use manager::{DownloadManager, ManagerError, ManagerEvent, NewDownload};
pub use paths::Paths;
pub use record::{DownloadKind, DownloadRecord, DownloadView, Status};
pub use settings::{Settings, Theme};
