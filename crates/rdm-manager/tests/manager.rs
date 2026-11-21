use std::time::Duration;

use axum::routing::get;
use axum::Router;
use rdm_core::DownloadRequest;
use rdm_manager::{DownloadManager, ManagerEvent, NewDownload, Paths, Settings, Status};

async fn server() -> String {
    let app = Router::new()
        .route("/a.zip", get(|| async { vec![1u8; 100_000] }))
        .route("/b.pdf", get(|| async { vec![2u8; 50_000] }))
        .route(
            "/slow.bin",
            get(|| async {
                let s = futures_stream();
                axum::body::Body::from_stream(s)
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

fn futures_stream(
) -> impl futures_util::Stream<Item = Result<Vec<u8>, std::io::Error>> + Send + 'static {
    // 100 KB that trickle out over ~10 s.
    futures_util::stream::unfold(0usize, |i| async move {
        if i >= 100 {
            return None;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        Some((Ok(vec![3u8; 1000]), i + 1))
    })
}

async fn wait_for(m: &DownloadManager, id: &str, status: Status) {
    for _ in 0..200 {
        if m.get(id).map(|v| v.status) == Some(status) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("{id} never became {status:?}: {:?}", m.get(id));
}

#[tokio::test]
async fn queue_categories_and_persistence() {
    let base = server().await;
    let dir = tempfile::tempdir().unwrap();
    let mut settings = Settings::with_download_dir(dir.path().join("dl"));
    settings.max_concurrent = 1;
    let m = DownloadManager::open_with(Paths::in_dir(&dir.path().join("cfg")), settings).unwrap();
    let mut events = m.subscribe();

    let a = m
        .add(NewDownload {
            request: DownloadRequest::new(format!("{base}/a.zip")),
            ..Default::default()
        })
        .unwrap();
    let b = m
        .add(NewDownload {
            request: DownloadRequest::new(format!("{base}/b.pdf")),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(
        m.get(&b).unwrap().status,
        Status::Queued,
        "only one runs at a time"
    );
    wait_for(&m, &a, Status::Completed).await;
    wait_for(&m, &b, Status::Completed).await;

    let va = m.get(&a).unwrap();
    assert_eq!(
        va.path.as_ref().unwrap(),
        &dir.path().join("dl/Compressed/a.zip")
    );
    assert_eq!(va.category.as_deref(), Some("compressed"));
    assert_eq!(
        std::fs::read(dir.path().join("dl/Documents/b.pdf"))
            .unwrap()
            .len(),
        50_000
    );
    assert!(matches!(
        events.recv().await.unwrap(),
        ManagerEvent::Added(_)
    ));

    // The list survives a restart.
    drop(m);
    let m = DownloadManager::open(Paths::in_dir(&dir.path().join("cfg"))).unwrap();
    assert_eq!(m.list().len(), 2);
    assert_eq!(m.list()[0].id, b, "newest first");

    m.remove(&a, true).await.unwrap();
    assert!(!dir.path().join("dl/Compressed/a.zip").exists());
    m.clear_completed();
    assert!(m.list().is_empty());
}

#[tokio::test]
async fn pause_and_resume() {
    let base = server().await;
    let dir = tempfile::tempdir().unwrap();
    let m = DownloadManager::open_with(
        Paths::in_dir(&dir.path().join("cfg")),
        Settings::with_download_dir(dir.path().join("dl")),
    )
    .unwrap();
    let id = m
        .add(NewDownload {
            request: DownloadRequest::new(format!("{base}/slow.bin")),
            ..Default::default()
        })
        .unwrap();
    wait_for(&m, &id, Status::Downloading).await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    m.pause(&id).unwrap();
    wait_for(&m, &id, Status::Paused).await;
    m.resume(&id).unwrap();
    for _ in 0..400 {
        if m.get(&id).unwrap().status == Status::Completed {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let v = m.get(&id).unwrap();
    // The server has no range support, so the download starts over on resume and still completes.
    assert_eq!(v.status, Status::Completed, "{v:?}");
    assert_eq!(std::fs::read(v.path.unwrap()).unwrap().len(), 100_000);
}

#[tokio::test]
async fn rejects_bad_urls() {
    let dir = tempfile::tempdir().unwrap();
    let m = DownloadManager::open_with(
        Paths::in_dir(dir.path()),
        Settings::with_download_dir(dir.path().join("dl")),
    )
    .unwrap();
    assert!(m
        .add(NewDownload {
            request: DownloadRequest::new("ftp://x/y"),
            ..Default::default()
        })
        .is_err());
    assert!(m
        .add(NewDownload {
            request: DownloadRequest::new("not a url"),
            ..Default::default()
        })
        .is_err());
}
