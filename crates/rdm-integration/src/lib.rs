//! The local HTTP endpoint browser extensions talk to (`http://127.0.0.1:8597`), compatible with
//! the XDM extension for Chrome, Edge and Firefox.
//!
//! The server never adds downloads itself: it turns what the browser sends into [`Capture`]s on a
//! channel, and the app decides (the GUI asks the user, headless mode adds them directly). That
//! keeps UI decisions out of the protocol code, unlike XDM where the server calls into the app.

pub mod capture;
pub mod messages;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{Request, State};
use axum::http::{header, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, post};
use axum::{Json, Router};
use rdm_core::DownloadRequest;
use rdm_manager::{DownloadKind, DownloadManager, NewDownload};
use serde::de::DeserializeOwned;
use tokio::sync::mpsc;

use crate::capture::MediaTracker;
use crate::messages::*;

/// Something the browser handed over.
#[derive(Debug, Clone)]
pub enum Capture {
    /// The browser intercepted a file download.
    Download {
        download: NewDownload,
        size: Option<u64>,
    },
    /// The user picked a captured video in the extension popup.
    Video(NewDownload),
    /// "Download all" links of a page.
    Batch(Vec<NewDownload>),
    /// Bring the window to the front (a second launch, or the extension's button).
    Show(Vec<String>),
}

const STATE_CHANGING: &[&str] = &[
    "/download",
    "/media",
    "/vid",
    "/batch",
    "/clear",
    "/clear-tab",
    "/tab-update",
    "/show",
    "/poll",
    "/preview",
];
const EXTENSION_ORIGINS: &[&str] = &[
    "chrome-extension://",
    "moz-extension://",
    "extension://",
    "safari-web-extension://",
];
const POLL_TIMEOUT: Duration = Duration::from_secs(25);
const MAX_BODY: usize = 8 * 1024 * 1024;

#[derive(Clone)]
struct AppState {
    manager: DownloadManager,
    media: Arc<MediaTracker>,
    captures: mpsc::UnboundedSender<Capture>,
    port: u16,
    instance_id: String,
}

pub struct IntegrationServer {
    state: AppState,
}

impl IntegrationServer {
    pub fn new(manager: DownloadManager, captures: mpsc::UnboundedSender<Capture>) -> Self {
        let port = manager.settings().integration_port;
        Self {
            state: AppState {
                manager,
                media: Arc::new(MediaTracker::default()),
                captures,
                port,
                instance_id: uuid::Uuid::new_v4().simple().to_string(),
            },
        }
    }

    pub fn media(&self) -> Arc<MediaTracker> {
        self.state.media.clone()
    }

    pub fn router(&self) -> Router {
        Router::new()
            .route("/sync", any(sync))
            .route("/poll", post(poll))
            .route("/download", post(download))
            .route("/batch", post(batch))
            .route("/media", post(media))
            .route("/vid", post(video))
            .route("/clear", post(clear))
            .route("/clear-tab", post(clear_tab))
            .route("/tab-update", post(tab_update))
            .route("/show", post(show))
            .route("/preview", post(|| async { StatusCode::NOT_FOUND }))
            .layer(axum::extract::DefaultBodyLimit::max(MAX_BODY))
            .layer(middleware::from_fn_with_state(self.state.clone(), filter))
            .with_state(self.state.clone())
    }

    /// Binds 127.0.0.1 on the configured port. Fails when the port is taken, which tells the caller
    /// another instance may be running.
    pub async fn bind(&self) -> std::io::Result<tokio::net::TcpListener> {
        tokio::net::TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], self.state.port))).await
    }

    pub async fn serve(self, listener: tokio::net::TcpListener) -> std::io::Result<()> {
        tracing::info!(addr = %listener.local_addr()?, "browser integration listening");
        axum::serve(listener, self.router()).await
    }
}

/// Asks a running instance on `port` to show its window. True when one answered.
pub async fn signal_running_instance(port: u16, args: Vec<String>) -> bool {
    let Ok(client) = rdm_core::reqwest::Client::builder()
        .timeout(Duration::from_secs(3))
        .no_proxy()
        .build()
    else {
        return false;
    };
    let body = serde_json::json!({ "args": args }).to_string();
    client
        .post(format!("http://127.0.0.1:{port}/show"))
        .header("content-type", "application/json")
        .body(body)
        .send()
        .await
        .is_ok_and(|r| r.status().is_success())
}

/// Turns away anything that is not the extension talking to this machine: a web page cannot reach
/// the server through DNS rebinding (Host check) or a cross-site form (Origin and method checks).
async fn filter(State(state): State<AppState>, request: Request, next: Next) -> Response {
    let headers = request.headers();
    let host = headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("");
    let allowed = [
        format!("127.0.0.1:{}", state.port),
        format!("localhost:{}", state.port),
    ];
    if !allowed.iter().any(|a| a.eq_ignore_ascii_case(host)) {
        return (StatusCode::FORBIDDEN, "Forbidden").into_response();
    }
    if let Some(origin) = headers.get(header::ORIGIN).and_then(|o| o.to_str().ok()) {
        let lower = origin.to_ascii_lowercase();
        if !EXTENSION_ORIGINS.iter().any(|s| lower.starts_with(s)) {
            return (StatusCode::FORBIDDEN, "Forbidden").into_response();
        }
    }
    if STATE_CHANGING.contains(&request.uri().path()) && request.method() != Method::POST {
        return (StatusCode::METHOD_NOT_ALLOWED, "Method Not Allowed").into_response();
    }
    next.run(request).await
}

fn decode<T: DeserializeOwned + Default>(body: &Bytes) -> T {
    if body.is_empty() {
        return T::default();
    }
    serde_json::from_slice(body).unwrap_or_else(|e| {
        tracing::warn!(error = %e, "invalid message from the browser");
        T::default()
    })
}

fn config(state: &AppState) -> ConfigDto {
    let s = state.manager.settings();
    let mut request_exts: Vec<String> = s.video_extensions.clone();
    request_exts.retain(|e| !e.is_empty());
    ConfigDto {
        enabled: s.browser_integration,
        file_exts: s.capture_extensions.clone(),
        blocked_hosts: s.blocked_hosts.clone(),
        request_file_exts: request_exts,
        media_types: vec![
            "audio/".into(),
            "video/".into(),
            "mpeg".into(),
            "dash".into(),
        ],
        matching_hosts: Vec::new(),
        video_list: state.media.video_list(),
        version: state.media.version(),
        instance_id: state.instance_id.clone(),
        app_version: env!("CARGO_PKG_VERSION").into(),
    }
}

fn sync_response(state: &AppState) -> Response {
    (
        [(
            header::CACHE_CONTROL,
            "max-age=0, no-cache, must-revalidate",
        )],
        Json(config(state)),
    )
        .into_response()
}

async fn sync(State(state): State<AppState>) -> Response {
    sync_response(&state)
}

async fn poll(State(state): State<AppState>, body: Bytes) -> Response {
    let req: PollRequest = decode(&body);
    if state.media.wait_change(req.version, POLL_TIMEOUT).await {
        sync_response(&state)
    } else {
        StatusCode::NO_CONTENT.into_response()
    }
}

fn request_of(msg: &ExtensionMessage, url: String) -> DownloadRequest {
    DownloadRequest {
        url,
        headers: msg.headers(),
        cookie: msg.cookie.clone(),
        referer: msg.referer.clone().or_else(|| msg.tab_url.clone()),
        user_agent: msg.user_agent.clone(),
    }
}

async fn download(State(state): State<AppState>, body: Bytes) -> Response {
    let msg: ExtensionMessage = decode(&body);
    if let Some(url) = msg
        .url
        .clone()
        .filter(|u| u.starts_with("http://") || u.starts_with("https://"))
    {
        let name = msg
            .filename
            .clone()
            .or_else(|| msg.file.clone())
            .or_else(|| {
                msg.response_header("content-disposition")
                    .and_then(|d| rdm_core::util::file_name_from_disposition(&d))
            })
            .map(|n| rdm_core::util::sanitize_file_name(&n));
        let size = msg.file_size.filter(|s| *s > 0).map(|s| s as u64);
        let download = NewDownload {
            request: request_of(&msg, url),
            file_name: name,
            page_url: msg.tab_url.clone(),
            ..Default::default()
        };
        let _ = state.captures.send(Capture::Download { download, size });
    }
    sync_response(&state)
}

async fn batch(State(state): State<AppState>, body: Bytes) -> Response {
    let msg: BatchMessage = decode(&body);
    let mut seen = std::collections::HashSet::new();
    let mut downloads = Vec::new();
    for group in &msg.groups {
        for item in &group.items {
            if !(item.url.starts_with("http://") || item.url.starts_with("https://"))
                || !seen.insert(item.url.clone())
            {
                continue;
            }
            downloads.push(NewDownload {
                request: DownloadRequest {
                    url: item.url.clone(),
                    headers: Vec::new(),
                    cookie: group.cookie.clone(),
                    referer: msg.referer.clone().or_else(|| msg.tab_url.clone()),
                    user_agent: msg.user_agent.clone(),
                },
                file_name: item.filename.clone(),
                page_url: msg.tab_url.clone(),
                ..Default::default()
            });
            if downloads.len() >= 5000 {
                break;
            }
        }
    }
    tracing::info!(links = downloads.len(), "batch from the browser");
    if !downloads.is_empty() {
        let _ = state.captures.send(Capture::Batch(downloads));
    }
    sync_response(&state)
}

async fn media(State(state): State<AppState>, body: Bytes) -> Response {
    let msg: ExtensionMessage = decode(&body);
    state
        .media
        .on_media(&msg, &state.manager.settings().blocked_hosts);
    sync_response(&state)
}

async fn video(State(state): State<AppState>, body: Bytes) -> Response {
    let msg: ExtensionMessage = decode(&body);
    if let Some(item) = msg.vid().and_then(|id| state.media.get(&id)) {
        let file_name = match item.kind {
            // The HLS downloader picks the extension from the output.
            DownloadKind::Hls { .. } => std::path::Path::new(&item.name)
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned()),
            DownloadKind::Http => Some(item.name.clone()),
        };
        let _ = state.captures.send(Capture::Video(NewDownload {
            request: item.request.clone(),
            kind: item.kind,
            file_name,
            ..Default::default()
        }));
    }
    sync_response(&state)
}

async fn clear(State(state): State<AppState>) -> Response {
    state.media.clear();
    sync_response(&state)
}

async fn clear_tab(State(state): State<AppState>, body: Bytes) -> Response {
    let msg: ExtensionMessage = decode(&body);
    if let Some(tab) = msg.tab_id.as_deref() {
        state.media.clear_tab(tab);
    }
    sync_response(&state)
}

async fn tab_update(State(state): State<AppState>, body: Bytes) -> Response {
    let msg: ExtensionMessage = decode(&body);
    if let (Some(tab), Some(title)) = (msg.tab_id.as_deref(), msg.tab_title.as_deref()) {
        state.media.tab_updated(tab, title);
    }
    sync_response(&state)
}

async fn show(State(state): State<AppState>, body: Bytes) -> Response {
    let req: ShowRequest = decode(&body);
    let _ = state.captures.send(Capture::Show(req.args));
    sync_response(&state)
}
