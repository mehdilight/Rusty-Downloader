//! Icons from the MingCute set (Apache-2.0, see `assets/icons/mingcute/NOTICE`), embedded in the
//! binary as SVG and tinted at draw time, so they follow the light/dark palette.

use eframe::egui::{self, Color32, ImageSource, Rect, Ui};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Plus,
    Pause,
    Play,
    Trash,
    Gear,
    Folder,
    Search,
    Download,
    Check,
    Clock,
    Warning,
    Tray,
    Film,
    Doc,
    Archive,
    Music,
    App,
    Tag,
    Broom,
    Sidebar,
    ChevronDown,
}

macro_rules! svg {
    ($name:literal) => {
        ImageSource::Bytes {
            uri: std::borrow::Cow::Borrowed(concat!("bytes://mingcute/", $name, ".svg")),
            bytes: egui::load::Bytes::Static(include_bytes!(concat!(
                "../../assets/icons/mingcute/",
                $name,
                ".svg"
            ))),
        }
    };
}

fn source(icon: Icon) -> ImageSource<'static> {
    match icon {
        Icon::Plus => svg!("add"),
        Icon::Pause => svg!("pause"),
        Icon::Play => svg!("play"),
        Icon::Trash => svg!("delete"),
        Icon::Gear => svg!("settings"),
        Icon::Folder => svg!("folder_open"),
        Icon::Search => svg!("search"),
        Icon::Download => svg!("download"),
        Icon::Check => svg!("check_circle"),
        Icon::Clock => svg!("time"),
        Icon::Warning => svg!("warning"),
        Icon::Tray => svg!("inbox"),
        Icon::Film => svg!("video"),
        Icon::Doc => svg!("file"),
        Icon::Archive => svg!("file_zip"),
        Icon::Music => svg!("music"),
        Icon::App => svg!("box"),
        Icon::Tag => svg!("tag"),
        Icon::Broom => svg!("broom"),
        Icon::Sidebar => svg!("sidebar"),
        Icon::ChevronDown => svg!("chevron_down"),
    }
}

/// Draws `icon` to fill `rect`, tinted with `color`.
pub fn paint(ui: &Ui, rect: Rect, icon: Icon, color: Color32) {
    // Rasterized at the screen's pixel density, so the glyphs stay crisp on Retina displays.
    egui::Image::new(source(icon))
        .tint(color)
        .fit_to_exact_size(rect.size())
        .paint_at(ui, rect);
}

/// The icon for a file by its extension.
pub fn for_file(name: &str) -> Icon {
    let ext = name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "mp4" | "mkv" | "webm" | "avi" | "mov" | "m4v" | "flv" | "wmv" | "ts" | "m3u8" | "3gp" => {
            Icon::Film
        }
        "mp3" | "aac" | "wav" | "flac" | "m4a" | "ogg" | "opus" | "ac3" => Icon::Music,
        "zip" | "rar" | "7z" | "gz" | "tar" | "tgz" | "bz2" | "xz" | "zst" => Icon::Archive,
        "exe" | "msi" | "msix" | "deb" | "rpm" | "pkg" | "appimage" | "apk" | "sh" | "iso"
        | "dmg" => Icon::App,
        _ => Icon::Doc,
    }
}
