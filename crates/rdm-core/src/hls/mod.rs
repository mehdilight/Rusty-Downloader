//! HLS (HTTP Live Streaming): playlist parsing and downloading.

mod downloader;
pub mod parser;

pub use downloader::{find_ffmpeg as find_ffmpeg_on_path, HlsDownload, HlsOptions, VariantChoice};
pub use parser::{
    parse, MasterPlaylist, MediaPlaylist, MediaSegment, Playlist, Rendition, Variant,
};
