//! End-to-end tests of the segmented downloader against a local server.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, Response, StatusCode};
use axum::routing::get;
use axum::Router;
use rdm_core::http::{HttpDownload, HttpOptions};
use rdm_core::{
    build_client, ClientOptions, DownloadRequest, DownloadStatus, Outcome, Progress, SpeedLimiter,
};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

#[derive(Clone)]
struct Server {
    data: Arc<Vec<u8>>,
    ranges: bool,
    length: bool,
    /// Bytes per second each response is throttled to (0 = full speed).
    throttle: usize,
}

fn data(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i * 7 % 251) as u8).collect()
}

async fn serve(State(s): State<Server>, headers: HeaderMap) -> Response<Body> {
    let total = s.data.len();
    let range = headers
        .get("range")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("bytes="))
        .and_then(|v| v.split_once('-'))
        .map(|(a, b)| {
            (
                a.parse::<usize>().unwrap(),
                b.parse::<usize>().map(|b| b + 1).unwrap_or(total),
            )
        });
    let (status, start, end) = match range {
        Some((a, b)) if s.ranges => (StatusCode::PARTIAL_CONTENT, a, b.min(total)),
        _ => (StatusCode::OK, 0, total),
    };
    let mut builder = Response::builder()
        .status(status)
        .header("content-type", "application/octet-stream")
        .header(
            "content-disposition",
            "attachment; filename=\"test file.bin\"",
        );
    if s.length {
        builder = builder.header("content-length", end - start);
    }
    if status == StatusCode::PARTIAL_CONTENT {
        builder = builder.header(
            "content-range",
            format!("bytes {start}-{}/{total}", end - 1),
        );
    }
    let body = s.data[start..end].to_vec();
    if s.throttle == 0 {
        return builder.body(Body::from(body)).unwrap();
    }
    let chunk = (s.throttle / 20).max(1);
    let stream = async_stream(body, chunk);
    builder.body(Body::from_stream(stream)).unwrap()
}

fn async_stream(
    body: Vec<u8>,
    chunk: usize,
) -> impl futures_util::Stream<Item = Result<Vec<u8>, std::io::Error>> {
    futures_util::stream::unfold((body, 0usize), move |(body, pos)| async move {
        if pos >= body.len() {
            return None;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        let end = (pos + chunk).min(body.len());
        Some((Ok(body[pos..end].to_vec()), (body, end)))
    })
}

fn same(got: &[u8], want: &[u8]) {
    let first = got.iter().zip(want).position(|(a, b)| a != b);
    let tail = first.map(|f| {
        (
            &got[f..(f + 8).min(got.len())],
            &want[f..(f + 8).min(want.len())],
            got[f..].iter().filter(|b| **b != 0).count(),
        )
    });
    assert!(
        first.is_none() && got.len() == want.len(),
        "len {} vs {}, first mismatch at {:?} {:?}",
        got.len(),
        want.len(),
        first,
        tail
    );
}

async fn start_server(server: Server) -> SocketAddr {
    let app = Router::new().route("/file", get(serve)).with_state(server);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    addr
}

fn download(addr: SocketAddr, dir: &std::path::Path) -> HttpDownload {
    HttpDownload {
        id: "t1".into(),
        request: DownloadRequest::new(format!("http://{addr}/file")),
        folder: dir.join("out"),
        file_name: None,
        state_dir: dir.join("state"),
    }
}

async fn run(
    d: &HttpDownload,
    options: HttpOptions,
    cancel: CancellationToken,
) -> (Result<Outcome, rdm_core::DownloadError>, Progress) {
    let client = build_client(&ClientOptions::default()).unwrap();
    let (tx, rx) = watch::channel(Progress::default());
    let r = d.run(client, options, tx, cancel).await;
    let p = rx.borrow().clone();
    (r, p)
}

#[tokio::test]
async fn downloads_with_many_segments() {
    let bytes = data(6 * 1024 * 1024 + 123);
    let addr = start_server(Server {
        data: Arc::new(bytes.clone()),
        ranges: true,
        length: true,
        throttle: 2_000_000,
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let d = download(addr, dir.path());
    let (r, p) = run(
        &d,
        HttpOptions {
            max_segments: 6,
            ..Default::default()
        },
        CancellationToken::new(),
    )
    .await;
    let Ok(Outcome::Completed { path, size }) = r else {
        panic!("{r:?}")
    };
    assert_eq!(path.file_name().unwrap(), "test file.bin");
    assert_eq!(size, bytes.len() as u64);
    same(&std::fs::read(&path).unwrap(), &bytes);
    assert!(
        p.segments.len() > 1,
        "the download was split: {}",
        p.segments.len()
    );
    assert_eq!(p.status, DownloadStatus::Completed);
    assert!(!d.part_path().exists());
    assert!(!d.state_path().exists());
}

#[tokio::test]
async fn pauses_and_resumes() {
    let bytes = data(4 * 1024 * 1024);
    let addr = start_server(Server {
        data: Arc::new(bytes.clone()),
        ranges: true,
        length: true,
        throttle: 1_000_000,
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let d = download(addr, dir.path());
    let cancel = CancellationToken::new();
    let c2 = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(1500)).await;
        c2.cancel();
    });
    let (r, p) = run(
        &d,
        HttpOptions {
            max_segments: 4,
            ..Default::default()
        },
        cancel,
    )
    .await;
    assert_eq!(r.unwrap(), Outcome::Paused);
    assert_eq!(p.status, DownloadStatus::Paused);
    assert!(p.downloaded > 0 && p.downloaded < bytes.len() as u64);
    assert!(d.state_path().exists());

    let (r, _) = run(
        &d,
        HttpOptions {
            max_segments: 4,
            ..Default::default()
        },
        CancellationToken::new(),
    )
    .await;
    let Ok(Outcome::Completed { path, .. }) = r else {
        panic!("{r:?}")
    };
    same(&std::fs::read(&path).unwrap(), &bytes);
}

#[tokio::test]
async fn server_without_ranges_uses_one_stream() {
    let bytes = data(2 * 1024 * 1024);
    let addr = start_server(Server {
        data: Arc::new(bytes.clone()),
        ranges: false,
        length: true,
        throttle: 0,
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let d = download(addr, dir.path());
    let (r, p) = run(&d, HttpOptions::default(), CancellationToken::new()).await;
    let Ok(Outcome::Completed { path, .. }) = r else {
        panic!("{r:?}")
    };
    same(&std::fs::read(&path).unwrap(), &bytes);
    assert_eq!(p.segments.len(), 1);
    assert!(!p.resumable);
}

#[tokio::test]
async fn unknown_size() {
    let bytes = data(300_000);
    let addr = start_server(Server {
        data: Arc::new(bytes.clone()),
        ranges: false,
        length: false,
        throttle: 3_000_000,
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let d = download(addr, dir.path());
    let (r, _) = run(&d, HttpOptions::default(), CancellationToken::new()).await;
    let Ok(Outcome::Completed { path, size }) = r else {
        panic!("{r:?}")
    };
    assert_eq!(size, bytes.len() as u64);
    same(&std::fs::read(&path).unwrap(), &bytes);
}

#[tokio::test]
async fn speed_limit_is_respected() {
    let bytes = data(600_000);
    let addr = start_server(Server {
        data: Arc::new(bytes.clone()),
        ranges: true,
        length: true,
        throttle: 0,
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let d = download(addr, dir.path());
    let started = std::time::Instant::now();
    let options = HttpOptions {
        limiters: vec![Arc::new(SpeedLimiter::new(300_000))],
        ..Default::default()
    };
    let (r, _) = run(&d, options, CancellationToken::new()).await;
    assert!(matches!(r, Ok(Outcome::Completed { .. })));
    assert!(
        started.elapsed() >= Duration::from_millis(1500),
        "{:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn missing_file_fails() {
    let dir = tempfile::tempdir().unwrap();
    let app = Router::new();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let d = download(addr, dir.path());
    let (r, p) = run(&d, HttpOptions::default(), CancellationToken::new()).await;
    assert!(
        matches!(r, Err(rdm_core::DownloadError::HttpStatus(404))),
        "{r:?}"
    );
    assert_eq!(p.status, DownloadStatus::Failed);
}
