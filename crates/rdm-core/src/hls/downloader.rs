//! Downloads an HLS stream: picks a variant, fetches its segments on several connections, decrypts
//! them, and joins them into one file. With ffmpeg on the PATH, a separate audio rendition is muxed
//! in and MPEG-TS output is remuxed to MP4.
//!
//! Segments are kept as files in a work folder until the end, so a paused download resumes with the
//! segments it has.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use aes::cipher::{block_padding::Pkcs7, BlockDecryptMut, KeyIvInit};
use futures_util::{stream, StreamExt};
use reqwest::header::RANGE;
use tokio::io::AsyncWriteExt;
use tokio::sync::{watch, Mutex};
use tokio_util::sync::CancellationToken;

use super::parser::{self, MasterPlaylist, MediaPlaylist, MediaSegment, Playlist};
use crate::error::{status_error, DownloadError};
use crate::limiter::SpeedLimiter;
use crate::progress::{DownloadStatus, Progress, SpeedMeter};
use crate::request::DownloadRequest;
use crate::util;
use crate::Outcome;

type Aes128CbcDec = cbc::Decryptor<aes::Aes128>;

/// Which variant of a master playlist to download.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum VariantChoice {
    /// The highest bandwidth.
    #[default]
    Best,
    /// The lowest bandwidth.
    Smallest,
    /// The variant at this index in the master playlist.
    Index(usize),
}

#[derive(Debug, Clone)]
pub struct HlsOptions {
    /// Segments fetched at once.
    pub concurrency: usize,
    pub max_retries: u32,
    pub limiters: Vec<Arc<SpeedLimiter>>,
    /// Path to ffmpeg, or None to look for it on the PATH.
    pub ffmpeg: Option<PathBuf>,
    /// Remux MPEG-TS output to MP4 when ffmpeg is available.
    pub remux_to_mp4: bool,
}

impl Default for HlsOptions {
    fn default() -> Self {
        Self {
            concurrency: 6,
            max_retries: 5,
            limiters: Vec::new(),
            ffmpeg: None,
            remux_to_mp4: true,
        }
    }
}

#[derive(Debug, Clone)]
pub struct HlsDownload {
    pub id: String,
    /// The playlist link (master or media).
    pub request: DownloadRequest,
    pub folder: PathBuf,
    /// Name to save as; the extension is set from the output format.
    pub file_name: Option<String>,
    pub state_dir: PathBuf,
    pub variant: VariantChoice,
}

/// One track to fetch: the video (or muxed) stream, or a separate audio rendition.
struct Track {
    label: &'static str,
    playlist: MediaPlaylist,
}

impl HlsDownload {
    pub fn work_dir(&self) -> PathBuf {
        self.state_dir.join(format!("{}.hls", self.id))
    }

    pub async fn discard(&self) {
        let _ = tokio::fs::remove_dir_all(self.work_dir()).await;
    }

    pub async fn run(
        &self,
        client: reqwest::Client,
        options: HlsOptions,
        progress: watch::Sender<Progress>,
        cancel: CancellationToken,
    ) -> Result<Outcome, DownloadError> {
        let result = tokio::select! {
            r = self.run_inner(&client, &options, &progress) => r,
            _ = cancel.cancelled() => Ok(Outcome::Paused),
        };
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
        client: &reqwest::Client,
        options: &HlsOptions,
        progress: &watch::Sender<Progress>,
    ) -> Result<Outcome, DownloadError> {
        progress.send_modify(|p| p.status = DownloadStatus::Connecting);
        let tracks = self.load_tracks(client).await?;
        let work = self.work_dir();
        tokio::fs::create_dir_all(&work).await?;

        let base_name = self.base_name();
        progress.send_modify(|p| {
            p.file_name = Some(format!("{base_name}.mp4"));
            p.resumable = true;
            p.status = DownloadStatus::Downloading;
        });

        let fetcher = Arc::new(Fetcher {
            client: client.clone(),
            request: self.request.clone(),
            limiters: options.limiters.clone(),
            keys: Mutex::new(HashMap::new()),
            downloaded: AtomicU64::new(0),
            done: AtomicUsize::new(0),
            active: AtomicUsize::new(0),
        });

        // Every piece of every track, with the file it is saved to.
        let mut jobs = Vec::new();
        for track in &tracks {
            if let Some(init) = &track.playlist.init {
                jobs.push((init.clone(), work.join(format!("{}-init.seg", track.label))));
            }
            for (i, seg) in track.playlist.segments.iter().enumerate() {
                jobs.push((
                    seg.clone(),
                    work.join(format!("{}-{i:06}.seg", track.label)),
                ));
            }
        }
        let total_jobs = jobs.len();
        let mut pending = Vec::new();
        for (seg, path) in jobs {
            match tokio::fs::metadata(&path).await {
                Ok(m) => {
                    fetcher.downloaded.fetch_add(m.len(), Ordering::Relaxed);
                    fetcher.done.fetch_add(1, Ordering::Relaxed);
                }
                Err(_) => pending.push((seg, path)),
            }
        }

        // Reports progress while the segments download.
        let reporter = {
            let fetcher = fetcher.clone();
            let progress = progress.clone();
            tokio::spawn(async move {
                let mut meter = SpeedMeter::new(fetcher.downloaded.load(Ordering::Relaxed));
                loop {
                    let bytes = fetcher.downloaded.load(Ordering::Relaxed);
                    let done = fetcher.done.load(Ordering::Relaxed);
                    let speed = meter.update(bytes);
                    // The size is estimated from the average segment until every segment is in.
                    let total = (done > 0).then(|| bytes * total_jobs as u64 / done as u64);
                    progress.send_modify(|p| {
                        p.downloaded = bytes;
                        p.total = total;
                        p.speed = speed;
                        p.eta = meter.eta(total.map(|t| t.saturating_sub(bytes)));
                        p.connections = fetcher.active.load(Ordering::Relaxed);
                    });
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
            })
        };

        // A failed segment does not stop the others: what finishes is kept for the next attempt.
        let results: Vec<Result<(), DownloadError>> =
            stream::iter(pending.into_iter().map(|(seg, path)| {
                let fetcher = fetcher.clone();
                let retries = options.max_retries;
                async move { fetcher.fetch_to_file(&seg, &path, retries).await }
            }))
            .buffer_unordered(options.concurrency.max(1))
            .collect()
            .await;
        reporter.abort();
        results.into_iter().collect::<Result<Vec<()>, _>>()?;

        progress.send_modify(|p| {
            p.status = DownloadStatus::Assembling;
            p.speed = 0.0;
            p.connections = 0;
        });
        let path = self.assemble(&tracks, &work, &base_name, options).await?;
        let size = tokio::fs::metadata(&path).await?.len();
        let _ = tokio::fs::remove_dir_all(&work).await;
        progress.send_modify(|p| {
            p.file_name = path.file_name().map(|n| n.to_string_lossy().into_owned());
            p.downloaded = size;
            p.total = Some(size);
        });
        Ok(Outcome::Completed { path, size })
    }

    fn base_name(&self) -> String {
        let name = self
            .file_name
            .clone()
            .or_else(|| util::file_name_from_url(&self.request.url))
            .unwrap_or_else(|| "video".into());
        let name = util::sanitize_file_name(&name);
        match Path::new(&name).extension().and_then(|e| e.to_str()) {
            Some(e)
                if ["m3u8", "m3u", "mp4", "ts", "mkv"]
                    .contains(&e.to_ascii_lowercase().as_str()) =>
            {
                Path::new(&name)
                    .file_stem()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            }
            _ => name,
        }
    }

    /// Fetches the playlist, follows a master playlist to its chosen variant, and adds the variant's
    /// separate audio rendition when it has one.
    async fn load_tracks(&self, client: &reqwest::Client) -> Result<Vec<Track>, DownloadError> {
        match fetch_playlist(client, &self.request, &self.request.url).await? {
            Playlist::Media(playlist) => Ok(vec![Track {
                label: "v",
                playlist,
            }]),
            Playlist::Master(master) => {
                let variant = pick_variant(&master, self.variant)?;
                tracing::info!(variant = %variant.describe(), "picked HLS variant");
                let Playlist::Media(video) =
                    fetch_playlist(client, &self.request, &variant.url).await?
                else {
                    return Err(DownloadError::InvalidResponse(
                        "variant is not a media playlist".into(),
                    ));
                };
                let mut tracks = vec![Track {
                    label: "v",
                    playlist: video,
                }];
                let audio = variant.audio_group.as_ref().and_then(|group| {
                    let in_group = || {
                        master
                            .renditions
                            .iter()
                            .filter(|r| r.kind == "AUDIO" && &r.group_id == group)
                    };
                    in_group()
                        .find(|r| r.default && r.url.is_some())
                        .or_else(|| in_group().find(|r| r.url.is_some()))
                });
                if let Some(url) = audio.and_then(|a| a.url.clone()) {
                    if let Playlist::Media(audio) =
                        fetch_playlist(client, &self.request, &url).await?
                    {
                        tracks.push(Track {
                            label: "a",
                            playlist: audio,
                        });
                    }
                }
                Ok(tracks)
            }
        }
    }

    async fn assemble(
        &self,
        tracks: &[Track],
        work: &Path,
        base_name: &str,
        options: &HlsOptions,
    ) -> Result<PathBuf, DownloadError> {
        let mut joined = Vec::new();
        for track in tracks {
            let fmp4 = track.playlist.init.is_some();
            let out = work.join(format!(
                "{}.{}",
                track.label,
                if fmp4 { "mp4" } else { "ts" }
            ));
            let mut file = tokio::fs::File::create(&out).await?;
            if track.playlist.init.is_some() {
                append(&mut file, &work.join(format!("{}-init.seg", track.label))).await?;
            }
            for i in 0..track.playlist.segments.len() {
                append(&mut file, &work.join(format!("{}-{i:06}.seg", track.label))).await?;
            }
            file.flush().await?;
            joined.push(out);
        }

        tokio::fs::create_dir_all(&self.folder).await?;
        let ffmpeg = options.ffmpeg.clone().or_else(find_ffmpeg);
        let video = &joined[0];
        let video_ext = video.extension().unwrap().to_string_lossy().into_owned();
        match (&ffmpeg, joined.get(1)) {
            (Some(ff), Some(audio)) => {
                let target = util::unique_path(&self.folder, &format!("{base_name}.mp4"));
                run_ffmpeg(ff, &[video, audio], &target).await?;
                Ok(target)
            }
            (Some(ff), None) if options.remux_to_mp4 && video_ext == "ts" => {
                let target = util::unique_path(&self.folder, &format!("{base_name}.mp4"));
                match run_ffmpeg(ff, &[video], &target).await {
                    Ok(()) => Ok(target),
                    Err(e) => {
                        tracing::warn!(error = %e, "remux failed; keeping the MPEG-TS file");
                        let _ = tokio::fs::remove_file(&target).await;
                        move_out(video, &self.folder, &format!("{base_name}.ts")).await
                    }
                }
            }
            _ => {
                // No ffmpeg: keep the tracks as they are, side by side.
                if let Some(audio) = joined.get(1) {
                    let ext = audio.extension().unwrap().to_string_lossy().into_owned();
                    move_out(audio, &self.folder, &format!("{base_name}.audio.{ext}")).await?;
                }
                move_out(video, &self.folder, &format!("{base_name}.{video_ext}")).await
            }
        }
    }
}

async fn move_out(from: &Path, folder: &Path, name: &str) -> Result<PathBuf, DownloadError> {
    let target = util::unique_path(folder, name);
    util::move_file(from, &target).await?;
    Ok(target)
}

async fn append(out: &mut tokio::fs::File, part: &Path) -> Result<(), DownloadError> {
    let mut input = tokio::fs::File::open(part).await?;
    tokio::io::copy(&mut input, out).await?;
    Ok(())
}

fn pick_variant(
    master: &MasterPlaylist,
    choice: VariantChoice,
) -> Result<&parser::Variant, DownloadError> {
    let v = match choice {
        VariantChoice::Best => master.variants.iter().max_by_key(|v| v.bandwidth),
        VariantChoice::Smallest => master.variants.iter().min_by_key(|v| v.bandwidth),
        VariantChoice::Index(i) => master.variants.get(i),
    };
    v.ok_or_else(|| DownloadError::InvalidResponse("no such variant".into()))
}

/// Fetches and parses the playlist at `url` with the headers of `request`.
pub async fn fetch_playlist(
    client: &reqwest::Client,
    request: &DownloadRequest,
    url: &str,
) -> Result<Playlist, DownloadError> {
    let response = request.apply(client.get(url)).send().await?;
    if !response.status().is_success() {
        return Err(status_error(response.status().as_u16()));
    }
    let final_url = response.url().to_string();
    let text = response.text().await?;
    parser::parse(&text, &final_url)
}

/// Looks for ffmpeg on the PATH.
pub fn find_ffmpeg() -> Option<PathBuf> {
    let exe = if cfg!(windows) {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    };
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|d| d.join(exe))
        .find(|p| p.is_file())
}

async fn run_ffmpeg(
    ffmpeg: &Path,
    inputs: &[&PathBuf],
    output: &Path,
) -> Result<(), DownloadError> {
    let mut cmd = tokio::process::Command::new(ffmpeg);
    cmd.arg("-hide_banner")
        .arg("-loglevel")
        .arg("error")
        .arg("-y");
    for input in inputs {
        cmd.arg("-i").arg(input);
    }
    for i in 0..inputs.len() {
        cmd.arg("-map").arg(format!("{i}"));
    }
    cmd.arg("-c").arg("copy").arg(output);
    cmd.stdin(std::process::Stdio::null());
    let out = cmd
        .output()
        .await
        .map_err(|e| DownloadError::Other(format!("could not run ffmpeg: {e}")))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(DownloadError::Other(format!(
            "ffmpeg failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )))
    }
}

struct Fetcher {
    client: reqwest::Client,
    request: DownloadRequest,
    limiters: Vec<Arc<SpeedLimiter>>,
    keys: Mutex<HashMap<String, [u8; 16]>>,
    downloaded: AtomicU64,
    done: AtomicUsize,
    active: AtomicUsize,
}

impl Fetcher {
    async fn fetch_to_file(
        &self,
        seg: &MediaSegment,
        path: &Path,
        retries: u32,
    ) -> Result<(), DownloadError> {
        let mut attempt = 0;
        loop {
            self.active.fetch_add(1, Ordering::Relaxed);
            let r = self.fetch_once(seg, path).await;
            self.active.fetch_sub(1, Ordering::Relaxed);
            match r {
                Ok(len) => {
                    self.done.fetch_add(1, Ordering::Relaxed);
                    self.downloaded.fetch_add(len, Ordering::Relaxed);
                    return Ok(());
                }
                Err(e) if e.is_fatal() || attempt >= retries => return Err(e),
                Err(e) => {
                    attempt += 1;
                    tracing::warn!(url = %seg.url, attempt, error = %e, "segment failed, retrying");
                    tokio::time::sleep(Duration::from_millis(500 << attempt.min(6))).await;
                }
            }
        }
    }

    async fn fetch_once(&self, seg: &MediaSegment, path: &Path) -> Result<u64, DownloadError> {
        let mut req = self.request.apply(self.client.get(&seg.url));
        if let Some((offset, len)) = seg.byte_range {
            req = req.header(RANGE, format!("bytes={offset}-{}", offset + len - 1));
        }
        let mut response = req.send().await?;
        if !response.status().is_success() {
            return Err(status_error(response.status().as_u16()));
        }
        let mut data = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            for l in &self.limiters {
                l.acquire(chunk.len()).await;
            }
            data.extend_from_slice(&chunk);
        }
        if let Some(key) = &seg.key {
            let k = self.key(&key.url).await?;
            data = Aes128CbcDec::new(&k.into(), &key.iv.into())
                .decrypt_padded_vec_mut::<Pkcs7>(&data)
                .map_err(|_| {
                    DownloadError::InvalidResponse("segment could not be decrypted".into())
                })?;
        }
        // Written under a temporary name, so a segment file that exists is always complete.
        let tmp = path.with_extension("tmp");
        tokio::fs::write(&tmp, &data).await?;
        tokio::fs::rename(&tmp, path).await?;
        Ok(data.len() as u64)
    }

    async fn key(&self, url: &str) -> Result<[u8; 16], DownloadError> {
        let mut keys = self.keys.lock().await;
        if let Some(k) = keys.get(url) {
            return Ok(*k);
        }
        let response = self.request.apply(self.client.get(url)).send().await?;
        if !response.status().is_success() {
            return Err(status_error(response.status().as_u16()));
        }
        let bytes = response.bytes().await?;
        let key: [u8; 16] = bytes.as_ref().try_into().map_err(|_| {
            DownloadError::InvalidResponse(format!("AES key is {} bytes, not 16", bytes.len()))
        })?;
        keys.insert(url.to_string(), key);
        Ok(key)
    }
}
