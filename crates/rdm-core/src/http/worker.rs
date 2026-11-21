//! One connection downloading one segment into the part file.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use reqwest::header::{CONTENT_RANGE, IF_RANGE, RANGE};
use reqwest::{Response, StatusCode};
use tokio::io::{AsyncSeekExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

use super::plan::SegmentPlan;
use crate::error::{status_error, DownloadError};
use crate::limiter::SpeedLimiter;
use crate::request::DownloadRequest;

/// Data is written to the part file in blocks of this size.
const WRITE_BLOCK: usize = 256 * 1024;

/// What workers of one download share.
pub(super) struct Shared {
    pub plan: Mutex<SegmentPlan>,
    pub client: reqwest::Client,
    pub request: DownloadRequest,
    pub validator: Option<String>,
    pub part_path: PathBuf,
    pub limiters: Vec<Arc<SpeedLimiter>>,
}

#[derive(Debug)]
pub(super) enum WorkerError {
    Cancelled,
    /// The server answered a range request with the whole file.
    RangeRefused,
    Failed(DownloadError),
}

impl From<DownloadError> for WorkerError {
    fn from(e: DownloadError) -> Self {
        WorkerError::Failed(e)
    }
}

impl From<std::io::Error> for WorkerError {
    fn from(e: std::io::Error) -> Self {
        WorkerError::Failed(e.into())
    }
}

pub(super) struct WorkerResult {
    pub segment: u64,
    pub result: Result<(), WorkerError>,
}

/// Downloads segment `id`, on `response` when the download's first connection is handed over.
pub(super) async fn run(
    shared: Arc<Shared>,
    id: u64,
    response: Option<Response>,
    cancel: CancellationToken,
) -> WorkerResult {
    let result = tokio::select! {
        r = download(&shared, id, response) => r,
        _ = cancel.cancelled() => Err(WorkerError::Cancelled),
    };
    WorkerResult {
        segment: id,
        result,
    }
}

async fn download(shared: &Shared, id: u64, response: Option<Response>) -> Result<(), WorkerError> {
    let (start, end) = shared
        .plan
        .lock()
        .unwrap()
        .range(id)
        .ok_or(WorkerError::Cancelled)?;
    if end == Some(start) {
        return Ok(());
    }
    let mut response = match response {
        Some(r) => r,
        None => connect(shared, start, end).await?,
    };

    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .open(&shared.part_path)
        .await?;
    file.seek(std::io::SeekFrom::Start(start)).await?;
    let mut buf: Vec<u8> = Vec::with_capacity(WRITE_BLOCK);

    loop {
        let chunk = response
            .chunk()
            .await
            .map_err(|e| WorkerError::Failed(e.into()))?;
        let Some(chunk) = chunk else {
            flush(shared, id, &mut file, &mut buf).await?;
            let plan = shared.plan.lock().unwrap();
            return match plan.get(id).and_then(|s| s.remaining()) {
                // Unknown size: the end of the stream is the end of the file.
                None => Ok(()),
                Some(0) => Ok(()),
                Some(_) => Err(DownloadError::Network(
                    "connection closed before the segment ended".into(),
                )
                .into()),
            };
        };
        for limiter in &shared.limiters {
            limiter.acquire(chunk.len()).await;
        }
        let take = shared.plan.lock().unwrap().claim(id, chunk.len() as u64) as usize;
        buf.extend_from_slice(&chunk[..take]);
        let done = shared.plan.lock().unwrap().fully_claimed(id);
        if buf.len() >= WRITE_BLOCK || done {
            flush(shared, id, &mut file, &mut buf).await?;
        }
        if done {
            return Ok(());
        }
    }
}

async fn flush(
    shared: &Shared,
    id: u64,
    file: &mut tokio::fs::File,
    buf: &mut Vec<u8>,
) -> Result<(), WorkerError> {
    if buf.is_empty() {
        return Ok(());
    }
    file.write_all(buf).await?;
    file.flush().await?;
    shared.plan.lock().unwrap().commit(id, buf.len() as u64);
    buf.clear();
    Ok(())
}

/// Requests bytes `start..end` (to the end of the file when `end` is None).
async fn connect(shared: &Shared, start: u64, end: Option<u64>) -> Result<Response, WorkerError> {
    let mut req = shared.request.apply(shared.client.get(&shared.request.url));
    let range = match end {
        Some(e) => format!("bytes={start}-{}", e - 1),
        None => format!("bytes={start}-"),
    };
    req = req.header(RANGE, range);
    if let Some(v) = &shared.validator {
        req = req.header(IF_RANGE, v);
    }
    let response = req
        .send()
        .await
        .map_err(|e| WorkerError::Failed(e.into()))?;
    match response.status() {
        StatusCode::PARTIAL_CONTENT => {
            let first = response
                .headers()
                .get(CONTENT_RANGE)
                .and_then(|v| v.to_str().ok())
                .and_then(parse_content_range)
                .map(|r| r.0);
            if first != Some(start) {
                return Err(DownloadError::InvalidResponse(
                    "Content-Range does not match the request".into(),
                )
                .into());
            }
            Ok(response)
        }
        StatusCode::OK if start == 0 => Ok(response),
        StatusCode::OK => Err(WorkerError::RangeRefused),
        s => Err(status_error(s.as_u16()).into()),
    }
}

/// Parses `bytes a-b/total`: (a, b, total), total None for `*`.
pub(super) fn parse_content_range(v: &str) -> Option<(u64, u64, Option<u64>)> {
    let v = v.trim().strip_prefix("bytes")?.trim();
    let (range, total) = v.split_once('/')?;
    let (a, b) = range.split_once('-')?;
    let total = match total.trim() {
        "*" => None,
        t => Some(t.parse().ok()?),
    };
    Some((a.trim().parse().ok()?, b.trim().parse().ok()?, total))
}

#[cfg(test)]
mod tests {
    use super::parse_content_range;

    #[test]
    fn content_range() {
        assert_eq!(
            parse_content_range("bytes 0-99/1000"),
            Some((0, 99, Some(1000)))
        );
        assert_eq!(parse_content_range("bytes 5-9/*"), Some((5, 9, None)));
        assert_eq!(parse_content_range("items 1-2/3"), None);
    }
}
