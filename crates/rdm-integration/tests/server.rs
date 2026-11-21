use rdm_integration::{Capture, IntegrationServer};
use rdm_manager::{DownloadManager, Paths, Settings};
use tokio::sync::mpsc;

async fn start() -> (
    String,
    u16,
    mpsc::UnboundedReceiver<Capture>,
    tempfile::TempDir,
) {
    let dir = tempfile::tempdir().unwrap();
    let mut settings = Settings::with_download_dir(dir.path().join("dl"));
    // Any free port.
    let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    settings.integration_port = probe.local_addr().unwrap().port();
    drop(probe);
    let port = settings.integration_port;
    let manager = DownloadManager::open_with(Paths::in_dir(dir.path()), settings).unwrap();
    let (tx, rx) = mpsc::unbounded_channel();
    let server = IntegrationServer::new(manager, tx);
    let listener = server.bind().await.unwrap();
    tokio::spawn(server.serve(listener));
    (format!("http://127.0.0.1:{port}"), port, rx, dir)
}

#[tokio::test]
async fn sync_download_and_filters() {
    let (base, _port, mut rx, _dir) = start().await;
    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    let sync: serde_json::Value = client
        .get(format!("{base}/sync"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(sync["enabled"], true);
    assert!(sync["fileExts"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e == "ZIP"));

    let r = client
        .post(format!("{base}/download"))
        .header("origin", "chrome-extension://abc")
        .json(&serde_json::json!({
            "url": "https://example.com/file.zip",
            "cookie": "a=b",
            "requestHeaders": {"Accept": ["*/*"]},
            "tabUrl": "https://example.com/page",
            "fileSize": 1234
        }))
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success());
    match rx.recv().await.unwrap() {
        Capture::Download { download, size } => {
            assert_eq!(download.request.url, "https://example.com/file.zip");
            assert_eq!(download.request.cookie.as_deref(), Some("a=b"));
            assert_eq!(
                download.request.referer.as_deref(),
                Some("https://example.com/page")
            );
            assert_eq!(size, Some(1234));
        }
        other => panic!("{other:?}"),
    }

    // A web page (not the extension) is turned away, and so is a GET to a state-changing path.
    let r = client
        .post(format!("{base}/download"))
        .header("origin", "https://evil.com")
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403);
    let r = client.get(format!("{base}/download")).send().await.unwrap();
    assert_eq!(r.status(), 405);
    let r = client
        .get(format!("{base}/sync"))
        .header("host", "evil.com")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403);
}

#[tokio::test]
async fn media_list_and_video_pick() {
    let (base, _port, mut rx, _dir) = start().await;
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let r: serde_json::Value = client
        .post(format!("{base}/media"))
        .json(&serde_json::json!({
            "url": "https://cdn.example.com/hls/master.m3u8",
            "tabId": "7",
            "tabTitle": "A talk",
            "manifestBody": "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1000000,RESOLUTION=1280x720\n720.m3u8\n"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let list = r["videoList"].as_array().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["text"], "A talk.mp4");
    let id = list[0]["id"].as_str().unwrap().to_string();

    client
        .post(format!("{base}/vid"))
        .json(&serde_json::json!({ "vid": id }))
        .send()
        .await
        .unwrap();
    match rx.recv().await.unwrap() {
        Capture::Video(d) => {
            assert_eq!(d.request.url, "https://cdn.example.com/hls/master.m3u8");
            assert_eq!(d.file_name.as_deref(), Some("A talk"));
        }
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn show_reaches_running_instance() {
    let (_base, port, mut rx, _dir) = start().await;
    assert!(rdm_integration::signal_running_instance(port, vec!["x".into()]).await);
    assert!(matches!(rx.recv().await.unwrap(), Capture::Show(a) if a == vec!["x".to_string()]));
}
