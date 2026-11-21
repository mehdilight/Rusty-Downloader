//! The manager: owns the list of downloads, runs them through a queue, and persists everything.
//!
//! XDM's `DownloadManager` is one 1900-line class mixing the list, the queue, the UI callbacks and
//! file handling. Here the list and its persistence are plain data ([`DownloadRecord`]), each run
//! is a task with a cancellation token and a progress channel, and UIs observe the manager through
//! [`DownloadManager::list`] snapshots and [`ManagerEvent`]s instead of callbacks.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};

use rdm_core::hls::{HlsDownload, HlsOptions};
use rdm_core::http::{HttpDownload, HttpOptions};
use rdm_core::{
    build_client, CancellationToken, ClientOptions, DownloadRequest, Outcome, Progress,
    SpeedLimiter,
};
use thiserror::Error;
use tokio::sync::{broadcast, watch};

use crate::category::match_category;
use crate::paths::{write_atomic, Paths};
use crate::record::{now_secs, DownloadKind, DownloadRecord, DownloadView, Status};
use crate::settings::Settings;

#[derive(Debug, Error)]
pub enum ManagerError {
    #[error("no download with id {0}")]
    NotFound(String),
    #[error("invalid URL: {0}")]
    InvalidUrl(String),
    #[error("could not save: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid proxy or client settings: {0}")]
    Client(String),
}

/// Something changed; UIs refresh what they show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManagerEvent {
    Added(String),
    Updated(String),
    Removed(String),
    Completed(String),
    Failed(String),
    SettingsChanged,
    /// Another launch or the browser asked to bring the window up.
    ShowWindow,
}

/// What to add.
#[derive(Debug, Clone, Default)]
pub struct NewDownload {
    pub request: DownloadRequest,
    pub kind: DownloadKind,
    pub file_name: Option<String>,
    /// None: the matching category's folder, else the download folder.
    pub folder: Option<PathBuf>,
    /// None: picked by the category rules.
    pub category: Option<String>,
    /// None: the "start immediately" setting.
    pub start: Option<bool>,
    /// The page the link was on, for category rules.
    pub page_url: Option<String>,
}

struct Running {
    cancel: CancellationToken,
    progress: watch::Receiver<Progress>,
}

struct Inner {
    paths: Paths,
    settings: RwLock<Settings>,
    records: Mutex<Vec<DownloadRecord>>,
    running: Mutex<HashMap<String, Running>>,
    client: RwLock<rdm_core::reqwest::Client>,
    limiter: Arc<SpeedLimiter>,
    events: broadcast::Sender<ManagerEvent>,
    runtime: tokio::runtime::Handle,
    /// Set by `shutdown`: nothing new starts.
    stopping: std::sync::atomic::AtomicBool,
}

/// A cheap, cloneable handle to the manager.
#[derive(Clone)]
pub struct DownloadManager {
    inner: Arc<Inner>,
}

fn client_for(settings: &Settings) -> Result<rdm_core::reqwest::Client, ManagerError> {
    build_client(&ClientOptions {
        proxy: settings.proxy.clone(),
        user_agent: settings.user_agent.clone(),
        insecure: settings.insecure_tls,
    })
    .map_err(|e| ManagerError::Client(e.to_string()))
}

impl DownloadManager {
    /// Loads settings and the download list from `paths`. Must be called inside a Tokio runtime;
    /// downloads run on it.
    pub fn open(paths: Paths) -> Result<Self, ManagerError> {
        let settings = Settings::load(&paths.settings_file()).unwrap_or_default();
        Self::open_with(paths, settings)
    }

    /// Like [`open`](Self::open), with settings given instead of loaded (first run, tests).
    pub fn open_with(paths: Paths, settings: Settings) -> Result<Self, ManagerError> {
        std::fs::create_dir_all(&paths.config_dir)?;
        std::fs::create_dir_all(&paths.state_dir)?;
        let mut records: Vec<DownloadRecord> = std::fs::read(paths.downloads_file())
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        // Whatever was running when the app last stopped carries on.
        for r in &mut records {
            if r.status == Status::Downloading {
                // Interrupted (a crash or a kill): queue it again so it resumes.
                r.status = Status::Queued;
            }
        }
        let client = client_for(&settings)?;
        let limiter = Arc::new(SpeedLimiter::new(settings.speed_limit_kib * 1024));
        let (events, _) = broadcast::channel(256);
        let manager = Self {
            inner: Arc::new(Inner {
                paths,
                settings: RwLock::new(settings),
                records: Mutex::new(records),
                running: Mutex::new(HashMap::new()),
                client: RwLock::new(client),
                limiter,
                events,
                runtime: tokio::runtime::Handle::current(),
                stopping: std::sync::atomic::AtomicBool::new(false),
            }),
        };
        manager.save_settings()?;
        manager.pump();
        Ok(manager)
    }

    pub fn subscribe(&self) -> broadcast::Receiver<ManagerEvent> {
        self.inner.events.subscribe()
    }

    pub fn emit(&self, event: ManagerEvent) {
        let _ = self.inner.events.send(event);
    }

    pub fn paths(&self) -> &Paths {
        &self.inner.paths
    }

    pub fn settings(&self) -> Settings {
        self.inner.settings.read().unwrap().clone()
    }

    /// Applies and saves new settings. Running downloads keep their connections; the speed limit
    /// and queue size apply at once.
    pub fn update_settings(&self, settings: Settings) -> Result<(), ManagerError> {
        let settings = settings.normalized();
        *self.inner.client.write().unwrap() = client_for(&settings)?;
        self.inner.limiter.set_rate(settings.speed_limit_kib * 1024);
        *self.inner.settings.write().unwrap() = settings;
        self.save_settings()?;
        self.emit(ManagerEvent::SettingsChanged);
        self.pump();
        Ok(())
    }

    fn save_settings(&self) -> Result<(), ManagerError> {
        let bytes = serde_json::to_vec_pretty(&*self.inner.settings.read().unwrap())
            .expect("settings serialize");
        write_atomic(&self.inner.paths.settings_file(), &bytes)?;
        Ok(())
    }

    fn save_records(&self) {
        let bytes = serde_json::to_vec_pretty(&*self.inner.records.lock().unwrap())
            .expect("records serialize");
        if let Err(e) = write_atomic(&self.inner.paths.downloads_file(), &bytes) {
            tracing::error!(error = %e, "could not save the download list");
        }
    }

    /// Every download, newest first, with live progress for running ones.
    pub fn list(&self) -> Vec<DownloadView> {
        let records = self.inner.records.lock().unwrap();
        let running = self.inner.running.lock().unwrap();
        records
            .iter()
            .rev()
            .map(|r| {
                let live = running.get(&r.id).map(|run| run.progress.borrow().clone());
                r.view(live.as_ref())
            })
            .collect()
    }

    pub fn get(&self, id: &str) -> Option<DownloadView> {
        self.list().into_iter().find(|v| v.id == id)
    }

    /// Adds a download and returns its id.
    pub fn add(&self, new: NewDownload) -> Result<String, ManagerError> {
        let parsed = url::Url::parse(&new.request.url)
            .map_err(|e| ManagerError::InvalidUrl(e.to_string()))?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(ManagerError::InvalidUrl(format!(
                "unsupported scheme {}",
                parsed.scheme()
            )));
        }
        let settings = self.settings();
        let guessed_name = new
            .file_name
            .clone()
            .or_else(|| rdm_core::util::file_name_from_url(&new.request.url));
        let category = match &new.category {
            Some(id) => settings.categories.iter().find(|c| &c.id == id),
            None => match_category(
                &settings.categories,
                guessed_name.as_deref(),
                Some(&new.request.url),
                new.page_url.as_deref(),
            ),
        };
        let folder = new
            .folder
            .clone()
            .or_else(|| category.map(|c| c.folder.clone()))
            .unwrap_or_else(|| settings.download_dir.clone());
        let start = new.start.unwrap_or(settings.start_immediately);
        let id = uuid::Uuid::new_v4().simple().to_string();
        let record = DownloadRecord {
            id: id.clone(),
            kind: new.kind,
            request: new.request,
            file_name: new
                .file_name
                .map(|n| rdm_core::util::sanitize_file_name(&n)),
            folder,
            category: category.map(|c| c.id.clone()),
            status: if start {
                Status::Queued
            } else {
                Status::Paused
            },
            total: None,
            downloaded: 0,
            error: None,
            added_at: now_secs(),
            completed_at: None,
            path: None,
            resumable: false,
        };
        tracing::info!(%id, url = %record.request.url, folder = %record.folder.display(), "download added");
        self.inner.records.lock().unwrap().push(record);
        self.save_records();
        self.emit(ManagerEvent::Added(id.clone()));
        self.pump();
        Ok(id)
    }

    /// Queues a paused or failed download (or restarts a completed one from scratch).
    pub fn resume(&self, id: &str) -> Result<(), ManagerError> {
        self.with_record(id, |r| {
            if matches!(
                r.status,
                Status::Paused | Status::Failed | Status::Completed
            ) {
                if r.status == Status::Completed {
                    r.downloaded = 0;
                    r.path = None;
                    r.completed_at = None;
                }
                r.status = Status::Queued;
                r.error = None;
            }
        })?;
        self.save_records();
        self.emit(ManagerEvent::Updated(id.into()));
        self.pump();
        Ok(())
    }

    /// Pauses a running or queued download; its progress is kept.
    pub fn pause(&self, id: &str) -> Result<(), ManagerError> {
        if let Some(run) = self.inner.running.lock().unwrap().get(id) {
            // The run's task records the pause when it stops.
            run.cancel.cancel();
            return Ok(());
        }
        self.with_record(id, |r| {
            if r.status == Status::Queued {
                r.status = Status::Paused;
            }
        })?;
        self.save_records();
        self.emit(ManagerEvent::Updated(id.into()));
        Ok(())
    }

    pub fn pause_all(&self) {
        let ids: Vec<String> = self
            .inner
            .records
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.status.is_active())
            .map(|r| r.id.clone())
            .collect();
        for id in ids {
            let _ = self.pause(&id);
        }
    }

    pub fn resume_all(&self) {
        let ids: Vec<String> = self
            .inner
            .records
            .lock()
            .unwrap()
            .iter()
            .filter(|r| matches!(r.status, Status::Paused | Status::Failed))
            .map(|r| r.id.clone())
            .collect();
        for id in ids {
            let _ = self.resume(&id);
        }
    }

    /// Removes a download from the list. Its unfinished data is always deleted; the finished file
    /// only with `delete_file`.
    pub async fn remove(&self, id: &str, delete_file: bool) -> Result<(), ManagerError> {
        let cancel = self
            .inner
            .running
            .lock()
            .unwrap()
            .get(id)
            .map(|r| r.cancel.clone());
        if let Some(c) = cancel {
            c.cancel();
            // Wait for the run to let go of its files.
            for _ in 0..100 {
                if !self.inner.running.lock().unwrap().contains_key(id) {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
        }
        let record = {
            let mut records = self.inner.records.lock().unwrap();
            let idx = records
                .iter()
                .position(|r| r.id == id)
                .ok_or_else(|| ManagerError::NotFound(id.into()))?;
            records.remove(idx)
        };
        self.http_job(&record).discard().await;
        self.hls_job(&record).discard().await;
        if delete_file {
            if let Some(path) = &record.path {
                let _ = tokio::fs::remove_file(path).await;
            }
        }
        self.save_records();
        self.emit(ManagerEvent::Removed(id.into()));
        Ok(())
    }

    /// Removes every completed download from the list (the files stay).
    pub fn clear_completed(&self) {
        let removed: Vec<String> = {
            let mut records = self.inner.records.lock().unwrap();
            let ids = records
                .iter()
                .filter(|r| r.status == Status::Completed)
                .map(|r| r.id.clone())
                .collect();
            records.retain(|r| r.status != Status::Completed);
            ids
        };
        self.save_records();
        for id in removed {
            self.emit(ManagerEvent::Removed(id));
        }
    }

    /// Pauses everything and saves; call before exiting.
    pub async fn shutdown(&self) {
        self.inner
            .stopping
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let interrupted: Vec<(String, CancellationToken)> = self
            .inner
            .running
            .lock()
            .unwrap()
            .iter()
            .map(|(id, r)| (id.clone(), r.cancel.clone()))
            .collect();
        for (_, c) in &interrupted {
            c.cancel();
        }
        for _ in 0..100 {
            if self.inner.running.lock().unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        // What was running resumes at the next start, like what was still queued.
        {
            let mut records = self.inner.records.lock().unwrap();
            for r in records
                .iter_mut()
                .filter(|r| interrupted.iter().any(|(id, _)| id == &r.id))
            {
                if r.status == Status::Paused {
                    r.status = Status::Queued;
                }
            }
        }
        self.save_records();
    }

    fn with_record<T>(
        &self,
        id: &str,
        f: impl FnOnce(&mut DownloadRecord) -> T,
    ) -> Result<T, ManagerError> {
        let mut records = self.inner.records.lock().unwrap();
        let r = records
            .iter_mut()
            .find(|r| r.id == id)
            .ok_or_else(|| ManagerError::NotFound(id.into()))?;
        Ok(f(r))
    }

    /// Starts queued downloads, oldest first, while there are free slots.
    fn pump(&self) {
        if self
            .inner
            .stopping
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            return;
        }
        let max = self.inner.settings.read().unwrap().max_concurrent;
        loop {
            let next = {
                let mut records = self.inner.records.lock().unwrap();
                let running = self.inner.running.lock().unwrap().len();
                if running >= max {
                    return;
                }
                let Some(r) = records.iter_mut().find(|r| r.status == Status::Queued) else {
                    return;
                };
                r.status = Status::Downloading;
                r.clone()
            };
            self.start_run(next);
        }
    }

    fn http_job(&self, r: &DownloadRecord) -> HttpDownload {
        HttpDownload {
            id: r.id.clone(),
            request: r.request.clone(),
            folder: r.folder.clone(),
            file_name: r.file_name.clone(),
            state_dir: self.inner.paths.state_dir.clone(),
        }
    }

    fn hls_job(&self, r: &DownloadRecord) -> HlsDownload {
        HlsDownload {
            id: r.id.clone(),
            request: r.request.clone(),
            folder: r.folder.clone(),
            file_name: r.file_name.clone(),
            state_dir: self.inner.paths.state_dir.clone(),
            variant: match r.kind {
                DownloadKind::Hls { variant } => variant,
                DownloadKind::Http => Default::default(),
            },
        }
    }

    fn start_run(&self, record: DownloadRecord) {
        let settings = self.settings();
        let client = self.inner.client.read().unwrap().clone();
        let limiters = vec![self.inner.limiter.clone()];
        let cancel = CancellationToken::new();
        let (tx, rx) = watch::channel(Progress {
            downloaded: record.downloaded,
            total: record.total,
            ..Default::default()
        });
        self.inner.running.lock().unwrap().insert(
            record.id.clone(),
            Running {
                cancel: cancel.clone(),
                progress: rx,
            },
        );
        self.emit(ManagerEvent::Updated(record.id.clone()));

        let manager = self.clone();
        let http = self.http_job(&record);
        let hls = self.hls_job(&record);
        self.inner.runtime.spawn(async move {
            let result = match record.kind {
                DownloadKind::Http => {
                    let options = HttpOptions {
                        max_segments: settings.max_segments,
                        max_retries: settings.max_retries,
                        limiters,
                    };
                    http.run(client, options, tx.clone(), cancel).await
                }
                DownloadKind::Hls { .. } => {
                    let options = HlsOptions {
                        concurrency: settings.max_segments,
                        max_retries: settings.max_retries.min(5),
                        limiters,
                        ffmpeg: settings.ffmpeg_path.clone(),
                        remux_to_mp4: settings.remux_to_mp4,
                    };
                    hls.run(client, options, tx.clone(), cancel).await
                }
            };
            let progress = tx.borrow().clone();
            manager.finish_run(&record.id, result, progress);
        });
    }

    fn finish_run(
        &self,
        id: &str,
        result: Result<Outcome, rdm_core::DownloadError>,
        progress: Progress,
    ) {
        self.inner.running.lock().unwrap().remove(id);
        let event = self
            .with_record(id, |r| {
                r.total = progress.total.or(r.total);
                r.downloaded = progress.downloaded;
                r.resumable = progress.resumable;
                if r.file_name.is_none() {
                    r.file_name = progress.file_name.clone();
                }
                match &result {
                    Ok(Outcome::Completed { path, size }) => {
                        r.status = Status::Completed;
                        r.path = Some(path.clone());
                        r.file_name = path.file_name().map(|n| n.to_string_lossy().into_owned());
                        r.total = Some(*size);
                        r.downloaded = *size;
                        r.completed_at = Some(now_secs());
                        ManagerEvent::Completed(id.into())
                    }
                    Ok(Outcome::Paused) => {
                        r.status = Status::Paused;
                        ManagerEvent::Updated(id.into())
                    }
                    Err(e) => {
                        tracing::warn!(%id, error = %e, "download failed");
                        r.status = Status::Failed;
                        r.error = Some(e.to_string());
                        ManagerEvent::Failed(id.into())
                    }
                }
            })
            .ok();
        self.save_records();
        if let Some(e) = event {
            self.emit(e);
        }
        self.pump();
    }
}
