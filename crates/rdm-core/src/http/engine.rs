//! The coordinator of a segmented download: probes the link, starts and splits segments, retries
//! failed ones, saves progress, and assembles the file.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use reqwest::header::{
    CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, LAST_MODIFIED, RANGE,
};
use reqwest::{Response, StatusCode};
use tokio::sync::watch;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use super::plan::SegmentPlan;
use super::state::{self, SavedState, STATE_VERSION};
use super::worker::{self, parse_content_range, Shared, WorkerError, WorkerResult};
use crate::error::{status_error, DownloadError};
use crate::limiter::SpeedLimiter;
use crate::progress::{DownloadStatus, Progress, SpeedMeter};
use crate::request::DownloadRequest;
use crate::util;
use crate::Outcome;

const TICK: Duration = Duration::from_millis(250);
const SPLIT_EVERY: Duration = Duration::from_secs(1);
const SAVE_EVERY: Duration = Duration::from_secs(3);

#[derive(Debug, Clone)]
pub struct HttpOptions {
    /// Most connections at once.
    pub max_segments: usize,
    /// Failures in a row a segment may have before the download fails.
    pub max_retries: u32,
    /// Every limiter the download's data passes through (e.g. its own and the global one).
    pub limiters: Vec<Arc<SpeedLimiter>>,
}

impl Default for HttpOptions {
    fn default() -> Self {
        Self {
            max_segments: 8,
            max_retries: 10,
            limiters: Vec::new(),
        }
    }
}

/// One HTTP download. `run` it to start or resume; cancel the token to pause.
#[derive(Debug, Clone)]
pub struct HttpDownload {
    /// Stable id: names the part file and the saved state.
    pub id: String,
    pub request: DownloadRequest,
    pub folder: PathBuf,
    /// The name to save as; None to take the server's.
    pub file_name: Option<String>,
    /// Where progress is saved between runs.
    pub state_dir: PathBuf,
}

impl HttpDownload {
    pub fn part_path(&self) -> PathBuf {
        self.folder.join(format!(".{}.rdpart", self.id))
    }

    pub fn state_path(&self) -> PathBuf {
        state::state_path(&self.state_dir, &self.id)
    }

    /// Deletes the part file and saved state of an unfinished download.
    pub async fn discard(&self) {
        let _ = tokio::fs::remove_file(self.part_path()).await;
        let _ = tokio::fs::remove_file(self.state_path()).await;
    }

    pub async fn run(
        &self,
        client: reqwest::Client,
        options: HttpOptions,
        progress: watch::Sender<Progress>,
        cancel: CancellationToken,
    ) -> Result<Outcome, DownloadError> {
        let result = self.run_inner(client, options, &progress, cancel).await;
        progress.send_modify(|p| {
            p.speed = 0.0;
            p.eta = None;
            p.connections = 0;
            p.status = match &result {
                Ok(Outcome::Completed { .. }) => DownloadStatus::Completed,
                Ok(Outcome::Paused) => DownloadStatus::Paused,
                Err(_) => DownloadStatus::Failed,
            };
        });
        result
    }

    async fn run_inner(
        &self,
        client: reqwest::Client,
        options: HttpOptions,
        progress: &watch::Sender<Progress>,
        cancel: CancellationToken,
    ) -> Result<Outcome, DownloadError> {
        tokio::fs::create_dir_all(&self.folder).await?;
        progress.send_modify(|p| p.status = DownloadStatus::Connecting);

        // Resume from saved progress when the part file is still there; else start over.
        let mut first_response = None;
        let saved = match state::load(&self.state_path()).await {
            Some(s) if s.resumable && tokio::fs::metadata(self.part_path()).await.is_ok() => s,
            _ => {
                let probe = tokio::select! {
                    r = self.probe(&client) => r?,
                    _ = cancel.cancelled() => return Ok(Outcome::Paused),
                };
                let file = tokio::fs::File::create(self.part_path()).await?;
                if let Some(total) = probe.state.total {
                    // Sparse on most file systems: reserves the size without writing it.
                    file.set_len(total).await?;
                }
                drop(file);
                state::save(&self.state_path(), &probe.state).await?;
                first_response = Some(probe.response);
                probe.state
            }
        };

        let plan = SegmentPlan::restore(&saved.segments, saved.total, saved.resumable);
        let shared = Arc::new(Shared {
            plan: Mutex::new(plan),
            client,
            request: self.request.clone(),
            validator: saved.validator.clone(),
            part_path: self.part_path(),
            limiters: options.limiters.clone(),
        });
        progress.send_modify(|p| {
            p.file_name = Some(saved.file_name.clone());
            p.total = saved.total;
            p.resumable = saved.resumable;
            p.content_type = saved.content_type.clone();
            p.status = DownloadStatus::Downloading;
        });

        let mut coordinator = Coordinator {
            download: self,
            shared,
            saved,
            options,
            workers: JoinSet::new(),
            cancel: cancel.child_token(),
            connection_limit: 0,
        };
        coordinator.connection_limit = coordinator.options.max_segments.max(1);
        coordinator.drive(first_response, progress, &cancel).await
    }

    /// The first request: learns the size, range support and name, and keeps the response so the
    /// first segment reads it instead of connecting again.
    async fn probe(&self, client: &reqwest::Client) -> Result<Probe, DownloadError> {
        let response = self
            .request
            .apply(client.get(&self.request.url))
            .header(RANGE, "bytes=0-")
            .send()
            .await?;
        let status = response.status();
        let headers = response.headers();
        let header = |name| {
            headers
                .get(name)
                .and_then(|v: &reqwest::header::HeaderValue| v.to_str().ok())
        };
        let (total, resumable) = match status {
            StatusCode::PARTIAL_CONTENT => {
                let range = header(CONTENT_RANGE).and_then(parse_content_range);
                match range {
                    Some((0, _, total)) => (total, total.is_some()),
                    _ => {
                        return Err(DownloadError::InvalidResponse(
                            "unexpected Content-Range".into(),
                        ))
                    }
                }
            }
            StatusCode::OK => (header(CONTENT_LENGTH).and_then(|v| v.parse().ok()), false),
            s => return Err(status_error(s.as_u16())),
        };
        let content_type = header(CONTENT_TYPE).map(str::to_string);
        let file_name = self
            .file_name
            .clone()
            .map(|n| util::sanitize_file_name(&n))
            .unwrap_or_else(|| {
                util::resolve_file_name(
                    header(CONTENT_DISPOSITION),
                    response.url().as_str(),
                    &self.request.url,
                    content_type.as_deref(),
                )
            });
        let validator = header(LAST_MODIFIED).map(str::to_string);
        let plan = SegmentPlan::new(total, resumable);
        tracing::info!(id = %self.id, ?total, resumable, %file_name, "probed");
        Ok(Probe {
            state: SavedState {
                version: STATE_VERSION,
                file_name,
                total,
                resumable,
                validator,
                content_type,
                segments: plan.save(),
            },
            response,
        })
    }
}

struct Probe {
    state: SavedState,
    response: Response,
}

struct Coordinator<'a> {
    download: &'a HttpDownload,
    shared: Arc<Shared>,
    saved: SavedState,
    options: HttpOptions,
    workers: JoinSet<WorkerResult>,
    cancel: CancellationToken,
    /// Lowered when the server refuses extra connections.
    connection_limit: usize,
}

impl Coordinator<'_> {
    async fn drive(
        &mut self,
        first_response: Option<Response>,
        progress: &watch::Sender<Progress>,
        pause: &CancellationToken,
    ) -> Result<Outcome, DownloadError> {
        if let Some(response) = first_response {
            let first = self.shared.plan.lock().unwrap().segments()[0].id;
            self.shared.plan.lock().unwrap().begin(first);
            self.spawn(first, Some(response));
        }
        self.schedule(false);

        let mut tick = tokio::time::interval(TICK);
        let mut meter = SpeedMeter::new(self.shared.plan.lock().unwrap().downloaded());
        let mut last_split = Instant::now();
        let mut last_save = Instant::now();

        let failure = loop {
            tokio::select! {
                _ = pause.cancelled() => break None,
                Some(joined) = self.workers.join_next() => {
                    let Ok(done) = joined else { continue };
                    if let Err(e) = self.on_worker_done(done) {
                        break Some(e);
                    }
                    if self.shared.plan.lock().unwrap().is_complete() {
                        return self.complete(progress).await;
                    }
                    self.schedule(false);
                }
                _ = tick.tick() => {
                    let split = last_split.elapsed() >= SPLIT_EVERY;
                    if split {
                        last_split = Instant::now();
                    }
                    self.schedule(split);
                    self.publish(progress, &mut meter);
                    if last_save.elapsed() >= SAVE_EVERY {
                        last_save = Instant::now();
                        self.save().await;
                    }
                }
            }
        };

        // Paused or failed: stop every connection, then record how far each segment got.
        self.cancel.cancel();
        while let Some(joined) = self.workers.join_next().await {
            if let Ok(done) = joined {
                self.shared.plan.lock().unwrap().stop(done.segment);
            }
        }
        self.save().await;
        self.publish(progress, &mut meter);
        match failure {
            None => Ok(Outcome::Paused),
            Some(e) => Err(e),
        }
    }

    /// Handles a worker that stopped. An error here fails the whole download.
    fn on_worker_done(&mut self, done: WorkerResult) -> Result<(), DownloadError> {
        let mut plan = self.shared.plan.lock().unwrap();
        match done.result {
            Ok(()) => {
                plan.finish(done.segment);
                Ok(())
            }
            Err(WorkerError::Cancelled) => {
                plan.stop(done.segment);
                Ok(())
            }
            Err(WorkerError::RangeRefused) => {
                tracing::warn!(
                    segment = done.segment,
                    "server refused a range request; no more splitting"
                );
                if plan.merge_into_previous(done.segment) {
                    Ok(())
                } else {
                    Err(DownloadError::NoResume)
                }
            }
            Err(WorkerError::Failed(e)) => {
                let others_running = plan.running() > 1;
                // A refusal while other connections are fine: the server limits connections per
                // client. Wait and use one connection less, as XDM does.
                let limited = matches!(
                    e,
                    DownloadError::LinkExpired(_) | DownloadError::HttpStatus(429 | 503)
                ) && others_running;
                if limited {
                    self.connection_limit = plan.running().saturating_sub(1).max(1);
                    tracing::info!(limit = self.connection_limit, "server limits connections");
                } else if e.is_fatal() {
                    return Err(e);
                }
                if !plan.resumable && plan.downloaded() > 0 {
                    // Without range support the only way to retry is to start over.
                    return Err(DownloadError::NoResume);
                }
                let failures = plan.get(done.segment).map(|s| s.failures).unwrap_or(0) + 1;
                if failures > self.options.max_retries {
                    return Err(e);
                }
                let delay = Duration::from_millis((500u64 << failures.min(6)).min(30_000));
                tracing::warn!(segment = done.segment, failures, ?delay, error = %e, "segment failed, retrying");
                plan.fail(done.segment, delay);
                Ok(())
            }
        }
    }

    /// Starts waiting segments while there are free connections, then (when `split` is set)
    /// splits the largest running segment into each slot still free.
    fn schedule(&mut self, split: bool) {
        let mut plan = self.shared.plan.lock().unwrap();
        let limit = self.connection_limit;
        let mut free = limit.saturating_sub(plan.running());
        let mut start = Vec::new();
        for id in plan.startable(Instant::now()) {
            if free == 0 {
                break;
            }
            plan.begin(id);
            start.push(id);
            free -= 1;
        }
        if split {
            while free > 0 {
                let Some(id) = plan.split_largest() else {
                    break;
                };
                plan.begin(id);
                start.push(id);
                free -= 1;
            }
        }
        drop(plan);
        for id in start {
            self.spawn(id, None);
        }
    }

    /// Runs a worker on `id`, which the caller has already marked running ([`SegmentPlan::begin`]).
    fn spawn(&mut self, id: u64, response: Option<Response>) {
        let shared = self.shared.clone();
        let cancel = self.cancel.clone();
        self.workers
            .spawn(worker::run(shared, id, response, cancel));
    }

    fn publish(&self, progress: &watch::Sender<Progress>, meter: &mut SpeedMeter) {
        let plan = self.shared.plan.lock().unwrap();
        let downloaded = plan.downloaded();
        let speed = meter.update(downloaded);
        let remaining = plan.total.map(|t| t.saturating_sub(downloaded));
        let segments = plan.progress();
        let connections = plan.running();
        let total = plan.total;
        drop(plan);
        progress.send_modify(|p| {
            p.downloaded = downloaded;
            p.total = total;
            p.speed = speed;
            p.eta = meter.eta(remaining);
            p.connections = connections;
            p.segments = segments;
        });
    }

    async fn save(&mut self) {
        {
            let plan = self.shared.plan.lock().unwrap();
            self.saved.segments = plan.save();
            self.saved.resumable = plan.resumable;
            self.saved.total = plan.total;
        }
        if let Err(e) = state::save(&self.download.state_path(), &self.saved).await {
            tracing::error!(error = %e, "could not save download state");
        }
    }

    async fn complete(
        &mut self,
        progress: &watch::Sender<Progress>,
    ) -> Result<Outcome, DownloadError> {
        self.cancel.cancel();
        while self.workers.join_next().await.is_some() {}
        progress.send_modify(|p| p.status = DownloadStatus::Assembling);
        let size = {
            let plan = self.shared.plan.lock().unwrap();
            plan.total.unwrap_or_else(|| plan.downloaded())
        };
        let part = self.download.part_path();
        {
            let file = tokio::fs::OpenOptions::new()
                .write(true)
                .open(&part)
                .await?;
            // An unknown size was never reserved; a known one must not have grown.
            file.set_len(size).await?;
            file.sync_all().await?;
        }
        let target = util::unique_path(&self.download.folder, &self.saved.file_name);
        util::move_file(&part, &target).await?;
        let _ = tokio::fs::remove_file(self.download.state_path()).await;
        let mut meter = SpeedMeter::new(size);
        self.publish(progress, &mut meter);
        progress.send_modify(|p| {
            p.file_name = target.file_name().map(|n| n.to_string_lossy().into_owned());
            p.downloaded = size;
            p.total = Some(size);
        });
        tracing::info!(path = %target.display(), size, "download complete");
        Ok(Outcome::Completed { path: target, size })
    }
}
