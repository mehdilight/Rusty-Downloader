//! Terminal front ends: a one-shot `get` and the windowless `daemon`.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use indicatif::{ProgressBar, ProgressStyle};
use rdm_core::hls::{HlsDownload, HlsOptions, VariantChoice};
use rdm_core::http::{HttpDownload, HttpOptions};
use rdm_core::{
    build_client, CancellationToken, ClientOptions, DownloadRequest, Outcome, Progress,
    SpeedLimiter,
};
use rdm_integration::{Capture, IntegrationServer};
use rdm_manager::{DownloadKind, DownloadManager, ManagerEvent, NewDownload, Paths};
use tokio::sync::{mpsc, watch};

#[derive(clap::Args)]
pub struct GetArgs {
    /// The link to download (an .m3u8 link downloads the HLS stream).
    pub url: String,
    /// Folder to save into.
    #[arg(short, long, default_value = ".")]
    pub output: PathBuf,
    /// File name (default: the server's).
    #[arg(short = 'O', long)]
    pub name: Option<String>,
    /// Connections.
    #[arg(short = 'n', long, default_value_t = 8)]
    pub segments: usize,
    /// Speed limit in KiB/s.
    #[arg(short, long)]
    pub limit: Option<u64>,
    /// Extra header, `Name: value` (repeatable).
    #[arg(short = 'H', long = "header")]
    pub headers: Vec<String>,
    /// Proxy URL (http://, https:// or socks5://).
    #[arg(long)]
    pub proxy: Option<String>,
    /// Treat the link as an HLS playlist even without an .m3u8 extension.
    #[arg(long)]
    pub hls: bool,
}

pub async fn get(args: GetArgs) -> anyhow::Result<()> {
    let client = build_client(&ClientOptions {
        proxy: args.proxy.clone(),
        ..Default::default()
    })?;
    let headers = args
        .headers
        .iter()
        .map(|h| {
            h.split_once(':')
                .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
                .context("header must be `Name: value`")
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    let request = DownloadRequest {
        url: args.url.clone(),
        headers,
        ..Default::default()
    };
    let limiters = args
        .limit
        .map(|l| vec![Arc::new(SpeedLimiter::new(l * 1024))])
        .unwrap_or_default();
    // Progress is kept next to the output, so running the same command again resumes.
    let state_dir = args.output.join(".rusty-downloader");
    let id = format!("get-{:016x}", hash(&args.url));

    let (tx, rx) = watch::channel(Progress::default());
    let cancel = CancellationToken::new();
    let ctrl_c = cancel.clone();
    tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            ctrl_c.cancel();
        }
    });
    let bar = tokio::spawn(show_progress(rx));

    let is_hls = args.hls
        || args
            .url
            .split(['?', '#'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase()
            .ends_with(".m3u8");
    let result = if is_hls {
        let job = HlsDownload {
            id,
            request,
            folder: args.output.clone(),
            file_name: args.name.clone(),
            state_dir,
            variant: VariantChoice::Best,
        };
        job.run(
            client,
            HlsOptions {
                concurrency: args.segments,
                limiters,
                ..Default::default()
            },
            tx,
            cancel,
        )
        .await
    } else {
        let job = HttpDownload {
            id,
            request,
            folder: args.output.clone(),
            file_name: args.name.clone(),
            state_dir,
        };
        job.run(
            client,
            HttpOptions {
                max_segments: args.segments,
                limiters,
                ..Default::default()
            },
            tx,
            cancel,
        )
        .await
    };
    let _ = bar.await;
    match result? {
        Outcome::Completed { path, size } => {
            eprintln!(
                "Saved {} ({})",
                path.display(),
                rdm_core::util::format_bytes(size)
            );
        }
        Outcome::Paused => eprintln!("Paused. Run the same command again to resume."),
    }
    Ok(())
}

fn hash(s: &str) -> u64 {
    // FNV-1a: stable across runs and platforms, unlike std's hasher.
    s.bytes().fold(0xcbf29ce484222325u64, |h, b| {
        (h ^ b as u64).wrapping_mul(0x100000001b3)
    })
}

async fn show_progress(mut rx: watch::Receiver<Progress>) {
    let bar = ProgressBar::new(0);
    bar.set_style(
        ProgressStyle::with_template(
            "{msg}\n{wide_bar:.cyan/blue} {bytes}/{total_bytes} {binary_bytes_per_sec} eta {eta}",
        )
        .unwrap()
        .progress_chars("━━─"),
    );
    loop {
        let p = rx.borrow_and_update().clone();
        if let Some(t) = p.total {
            bar.set_length(t);
        }
        bar.set_position(p.downloaded);
        bar.set_message(format!(
            "{} · {} connection{}",
            p.file_name.clone().unwrap_or_else(|| "connecting…".into()),
            p.connections,
            if p.connections == 1 { "" } else { "s" }
        ));
        use rdm_core::DownloadStatus::*;
        if matches!(p.status, Completed | Paused | Failed) {
            bar.finish_and_clear();
            return;
        }
        tokio::select! {
            r = rx.changed() => if r.is_err() { bar.finish_and_clear(); return; },
            _ = tokio::time::sleep(Duration::from_millis(500)) => {}
        }
    }
}

/// Turns a browser capture into a download without asking (headless mode).
pub fn add_capture(manager: &DownloadManager, capture: Capture) {
    let downloads = match capture {
        Capture::Download { download, .. } | Capture::Video(download) => vec![download],
        Capture::Batch(list) => list,
        Capture::Show(args) => urls_to_downloads(&args),
    };
    for d in downloads {
        if let Err(e) = manager.add(d) {
            tracing::warn!(error = %e, "could not add download");
        }
    }
}

pub fn urls_to_downloads(urls: &[String]) -> Vec<NewDownload> {
    urls.iter()
        .filter(|u| u.starts_with("http://") || u.starts_with("https://"))
        .map(|u| NewDownload {
            request: DownloadRequest::new(u.clone()),
            kind: if u
                .split(['?', '#'])
                .next()
                .unwrap_or("")
                .to_ascii_lowercase()
                .ends_with(".m3u8")
            {
                DownloadKind::Hls {
                    variant: VariantChoice::Best,
                }
            } else {
                DownloadKind::Http
            },
            ..Default::default()
        })
        .collect()
}

pub async fn daemon(urls: Vec<String>) -> anyhow::Result<()> {
    let paths = Paths::for_user();
    let settings = rdm_manager::Settings::load(&paths.settings_file()).unwrap_or_default();
    let (tx, mut rx) = mpsc::unbounded_channel();

    // The integration port is also the single-instance lock.
    let manager = DownloadManager::open(paths)?;
    let server = IntegrationServer::new(manager.clone(), tx);
    match server.bind().await {
        Ok(listener) => {
            tokio::spawn(server.serve(listener));
        }
        Err(_)
            if rdm_integration::signal_running_instance(
                settings.integration_port,
                urls.clone(),
            )
            .await =>
        {
            eprintln!("Rusty Downloader is already running; handed the links over to it.");
            return Ok(());
        }
        Err(e) => {
            tracing::warn!(error = %e, "browser integration is off: port {} is taken", settings.integration_port)
        }
    }
    for d in urls_to_downloads(&urls) {
        manager.add(d)?;
    }
    let mut events = manager.subscribe();
    eprintln!("Rusty Downloader is running without a window. Press Ctrl+C to stop.");
    loop {
        tokio::select! {
            Some(capture) = rx.recv() => add_capture(&manager, capture),
            Ok(event) = events.recv() => match event {
                ManagerEvent::Completed(id) => if let Some(v) = manager.get(&id) { eprintln!("✓ {}", v.file_name) },
                ManagerEvent::Failed(id) => if let Some(v) = manager.get(&id) { eprintln!("✗ {}: {}", v.file_name, v.error.unwrap_or_default()) },
                _ => {}
            },
            _ = tokio::signal::ctrl_c() => break,
        }
    }
    manager.shutdown().await;
    Ok(())
}
