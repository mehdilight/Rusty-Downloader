//! End-to-end test of the HLS downloader: master playlist, AES-128 segments, resume.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use aes::cipher::{block_padding::Pkcs7, BlockEncryptMut, KeyIvInit};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::get;
use axum::Router;
use rdm_core::hls::{HlsDownload, HlsOptions, VariantChoice};
use rdm_core::{build_client, ClientOptions, DownloadRequest, Outcome, Progress};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

const KEY: [u8; 16] = *b"0123456789abcdef";
const SEGMENTS: usize = 5;

fn plain(i: usize) -> Vec<u8> {
    vec![i as u8 + 1; 1000 + i * 37]
}

#[derive(Clone)]
struct S {
    fail_segment_3: Arc<AtomicUsize>,
}

async fn file(State(s): State<S>, Path(name): Path<String>) -> Result<Vec<u8>, StatusCode> {
    match name.as_str() {
        "master.m3u8" => Ok(b"#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=100\nlow.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=900,RESOLUTION=1280x720\nhigh.m3u8\n".to_vec()),
        "high.m3u8" => {
            let mut p = String::from("#EXTM3U\n#EXT-X-TARGETDURATION:4\n#EXT-X-KEY:METHOD=AES-128,URI=\"key\"\n");
            for i in 0..SEGMENTS {
                p += &format!("#EXTINF:4.0,\nseg{i}.ts\n");
            }
            p += "#EXT-X-ENDLIST\n";
            Ok(p.into_bytes())
        }
        "key" => Ok(KEY.to_vec()),
        n if n.starts_with("seg") => {
            let i: usize = n[3..4].parse().unwrap();
            if i == 3 && s.fail_segment_3.load(Ordering::SeqCst) > 0 {
                s.fail_segment_3.fetch_sub(1, Ordering::SeqCst);
                return Err(StatusCode::NOT_FOUND);
            }
            let mut iv = [0u8; 16];
            iv[8..].copy_from_slice(&(i as u64).to_be_bytes());
            Ok(cbc::Encryptor::<aes::Aes128>::new(&KEY.into(), &iv.into()).encrypt_padded_vec_mut::<Pkcs7>(&plain(i)))
        }
        _ => Err(StatusCode::NOT_FOUND),
    }
}

#[tokio::test]
async fn downloads_encrypted_variant_and_resumes_after_failure() {
    let state = S {
        fail_segment_3: Arc::new(AtomicUsize::new(1)),
    };
    let app = Router::new()
        .route("/v/{name}", get(file))
        .with_state(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let dir = tempfile::tempdir().unwrap();
    let d = HlsDownload {
        id: "h1".into(),
        request: DownloadRequest::new(format!("http://{addr}/v/master.m3u8")),
        folder: dir.path().join("out"),
        file_name: Some("My Video".into()),
        state_dir: dir.path().join("state"),
        variant: VariantChoice::Best,
    };
    let client = build_client(&ClientOptions::default()).unwrap();
    let options = HlsOptions {
        remux_to_mp4: false,
        max_retries: 0,
        ffmpeg: None,
        ..Default::default()
    };

    // Segment 3 fails once with a 404 (fatal): the run fails, keeping the other segments.
    let (tx, _rx) = watch::channel(Progress::default());
    let r = d
        .run(
            client.clone(),
            options.clone(),
            tx,
            CancellationToken::new(),
        )
        .await;
    assert!(r.is_err());
    assert!(d.work_dir().join("v-000000.seg").exists());

    let (tx, rx) = watch::channel(Progress::default());
    let r = d.run(client, options, tx, CancellationToken::new()).await;
    let Ok(Outcome::Completed { path, size }) = r else {
        panic!("{r:?}")
    };
    let expected: Vec<u8> = (0..SEGMENTS).flat_map(plain).collect();
    assert_eq!(path.file_name().unwrap(), "My Video.ts");
    assert_eq!(size, expected.len() as u64);
    assert!(std::fs::read(&path).unwrap() == expected);
    assert!(!d.work_dir().exists());
    assert_eq!(rx.borrow().downloaded, size);
}
