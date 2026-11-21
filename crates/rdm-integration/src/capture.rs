//! Media the browser reported (`/media`), offered in the extension's popup until picked.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use rdm_core::hls::{self, Playlist, VariantChoice};
use rdm_core::DownloadRequest;
use rdm_manager::DownloadKind;

use crate::messages::{ExtensionMessage, VideoItem};

#[derive(Debug, Clone)]
pub struct CapturedMedia {
    pub id: u64,
    pub name: String,
    pub info: String,
    pub tab_id: Option<String>,
    pub request: DownloadRequest,
    pub kind: DownloadKind,
}

/// Segment and fragment types that are never offered on their own.
const SEGMENT_EXTENSIONS: &[&str] = &["ts", "m4s", "m4f", "aac", "vtt", "key", "mpd"];

#[derive(Default)]
pub struct MediaTracker {
    items: Mutex<Vec<CapturedMedia>>,
    next_id: AtomicU64,
    /// Bumped on every change, for the extension's long poll.
    version: AtomicU64,
    changed: tokio::sync::Notify,
}

impl MediaTracker {
    pub fn version(&self) -> u64 {
        self.version.load(Ordering::SeqCst)
    }

    pub fn bump(&self) {
        self.version.fetch_add(1, Ordering::SeqCst);
        self.changed.notify_waiters();
    }

    /// Waits until the version passes `seen` or `timeout` elapses; true when it changed.
    pub async fn wait_change(&self, seen: u64, timeout: std::time::Duration) -> bool {
        let notified = self.changed.notified();
        if self.version() != seen {
            return true;
        }
        tokio::time::timeout(timeout, notified).await.is_ok()
    }

    pub fn items(&self) -> Vec<CapturedMedia> {
        self.items.lock().unwrap().clone()
    }

    pub fn get(&self, id: &str) -> Option<CapturedMedia> {
        let id: u64 = id.parse().ok()?;
        self.items
            .lock()
            .unwrap()
            .iter()
            .find(|m| m.id == id)
            .cloned()
    }

    pub fn clear(&self) {
        self.items.lock().unwrap().clear();
        self.bump();
    }

    pub fn clear_tab(&self, tab_id: &str) {
        self.items
            .lock()
            .unwrap()
            .retain(|m| m.tab_id.as_deref() != Some(tab_id));
        self.bump();
    }

    /// The tab's title changed: rename its captures.
    pub fn tab_updated(&self, tab_id: &str, title: &str) {
        let mut items = self.items.lock().unwrap();
        for m in items
            .iter_mut()
            .filter(|m| m.tab_id.as_deref() == Some(tab_id))
        {
            let ext = std::path::Path::new(&m.name)
                .extension()
                .map(|e| e.to_string_lossy().into_owned());
            m.name = media_name(title, ext.as_deref());
        }
        drop(items);
        self.bump();
    }

    /// Looks at a `/media` report and keeps it if it is something to offer. Returns whether it was kept.
    pub fn on_media(&self, msg: &ExtensionMessage, blocked_hosts: &[String]) -> bool {
        let Some(url) = msg.url.clone() else {
            return false;
        };
        let Ok(parsed) = url::Url::parse(&url) else {
            return false;
        };
        let host = parsed.host_str().unwrap_or("");
        if blocked_hosts
            .iter()
            .any(|b| !b.is_empty() && host.ends_with(b.as_str()))
        {
            return false;
        }
        let ext = parsed
            .path_segments()
            .and_then(|mut s| s.next_back())
            .and_then(|f| f.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()));
        let mime = msg
            .mime_type
            .clone()
            .or_else(|| msg.response_header("content-type"))
            .unwrap_or_default()
            .to_ascii_lowercase();
        let is_hls = ext.as_deref() == Some("m3u8") || mime.contains("mpegurl");
        if !is_hls
            && (ext
                .as_deref()
                .is_some_and(|e| SEGMENT_EXTENSIONS.contains(&e))
                || mime.contains("mp2t")
                || mime.contains("dash"))
        {
            return false;
        }

        let request = DownloadRequest {
            url: url.clone(),
            headers: msg.headers(),
            cookie: msg.cookie.clone(),
            referer: msg.referer.clone().or_else(|| msg.tab_url.clone()),
            user_agent: msg.user_agent.clone(),
        };
        let title = msg.tab_title.clone().unwrap_or_else(|| "video".into());
        let mut items = self.items.lock().unwrap();
        if let Some(existing) = items.iter_mut().find(|m| m.request.url == url) {
            // Seen before. If it now plays in another tab (a reload in a new tab, or a browser
            // restart that never cleared the old one), it belongs to that tab from now on.
            if existing.tab_id == msg.tab_id {
                return false;
            }
            existing.tab_id = msg.tab_id.clone();
            existing.request = request;
            let ext = std::path::Path::new(&existing.name)
                .extension()
                .map(|e| e.to_string_lossy().into_owned());
            existing.name = media_name(&title, ext.as_deref());
            drop(items);
            self.bump();
            return true;
        }

        let (kind, name, info) = if is_hls {
            let body = msg
                .manifest_body
                .as_deref()
                .and_then(|b| hls::parse(b, &url).ok());
            // The variant playlists of a master already offered are not offered again.
            let same_tab_hls = items
                .iter()
                .any(|m| m.tab_id == msg.tab_id && matches!(m.kind, DownloadKind::Hls { .. }));
            let info = match &body {
                Some(Playlist::Master(m)) => {
                    let best = m
                        .variants
                        .iter()
                        .max_by_key(|v| v.bandwidth)
                        .map(|v| v.describe())
                        .unwrap_or_default();
                    format!("HLS · {} variants · best {best}", m.variants.len())
                }
                Some(Playlist::Media(p)) => {
                    if same_tab_hls {
                        return false;
                    }
                    format!(
                        "HLS · {}",
                        rdm_core::util::format_duration(p.total_duration as u64)
                    )
                }
                None => {
                    if same_tab_hls {
                        return false;
                    }
                    "HLS stream".to_string()
                }
            };
            (
                DownloadKind::Hls {
                    variant: VariantChoice::Best,
                },
                media_name(&title, Some("mp4")),
                info,
            )
        } else {
            let ext = ext.or_else(|| rdm_core::util::extension_for_mime(&mime).map(str::to_string));
            let size = msg
                .file_size
                .filter(|s| *s > 0)
                .map(|s| s as u64)
                .or_else(|| {
                    msg.response_header("content-length")
                        .and_then(|v| v.parse().ok())
                });
            // Tiny responses are thumbnails, beacons, previews.
            if size.is_some_and(|s| s < 100 * 1024) {
                return false;
            }
            let info = match size {
                Some(s) => format!(
                    "{} · {}",
                    ext.as_deref().unwrap_or("media").to_uppercase(),
                    rdm_core::util::format_bytes(s)
                ),
                None => ext.as_deref().unwrap_or("media").to_uppercase(),
            };
            (DownloadKind::Http, media_name(&title, ext.as_deref()), info)
        };
        let id = self.next_id.fetch_add(1, Ordering::SeqCst) + 1;
        items.push(CapturedMedia {
            id,
            name,
            info,
            tab_id: msg.tab_id.clone(),
            request,
            kind,
        });
        drop(items);
        self.bump();
        true
    }

    pub fn video_list(&self) -> Vec<VideoItem> {
        self.items
            .lock()
            .unwrap()
            .iter()
            .map(|m| VideoItem {
                id: m.id.to_string(),
                text: m.name.clone(),
                info: m.info.clone(),
                tab_id: m.tab_id.clone(),
                previewable: false,
                subtitle: false,
                badge: None,
                playlist_captured: false,
                playlist_hint: None,
            })
            .collect()
    }
}

fn media_name(title: &str, ext: Option<&str>) -> String {
    let base = rdm_core::util::sanitize_file_name(title.trim());
    match ext {
        Some(e) => format!("{base}.{e}"),
        None => base,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(url: &str, tab: &str) -> ExtensionMessage {
        ExtensionMessage {
            url: Some(url.into()),
            tab_id: Some(tab.into()),
            tab_title: Some("Cat: video?".into()),
            file_size: Some(5_000_000),
            ..Default::default()
        }
    }

    #[test]
    fn keeps_media_and_skips_segments() {
        let t = MediaTracker::default();
        assert!(t.on_media(&msg("https://v.com/a.mp4", "1"), &[]));
        assert!(
            !t.on_media(&msg("https://v.com/a.mp4", "1"), &[]),
            "duplicate"
        );
        assert!(!t.on_media(&msg("https://v.com/seg1.ts", "1"), &[]));
        assert!(!t.on_media(
            &msg("https://blocked.org/a.mp4", "1"),
            &["blocked.org".into()]
        ));
        assert!(t.on_media(&msg("https://v.com/master.m3u8", "1"), &[]));
        assert!(
            !t.on_media(&msg("https://v.com/720p.m3u8", "1"), &[]),
            "variant of an offered stream"
        );
        let items = t.items();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].name, "Cat_ video_.mp4");
        assert!(matches!(items[1].kind, DownloadKind::Hls { .. }));
        t.clear_tab("1");
        assert!(t.items().is_empty());
    }
}
