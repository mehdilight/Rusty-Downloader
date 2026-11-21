//! An m3u8 parser covering what downloading needs: master playlists (variants and alternative
//! renditions) and media playlists (segments, byte ranges, AES-128 keys, init sections).
//!
//! Ported from XDM's `HlsParser`, as one pass that decides between master and media playlist by
//! its tags instead of the caller guessing.

use std::collections::HashMap;

use url::Url;

use crate::error::DownloadError;

#[derive(Debug, Clone, PartialEq)]
pub enum Playlist {
    Master(MasterPlaylist),
    Media(MediaPlaylist),
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct MasterPlaylist {
    pub variants: Vec<Variant>,
    pub renditions: Vec<Rendition>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Variant {
    pub url: String,
    pub bandwidth: u64,
    pub resolution: Option<(u32, u32)>,
    pub codecs: Option<String>,
    pub audio_group: Option<String>,
    pub name: Option<String>,
}

impl Variant {
    /// e.g. `1920x1080, 5.2 Mbps`.
    pub fn describe(&self) -> String {
        let mut parts = Vec::new();
        if let Some((w, h)) = self.resolution {
            parts.push(format!("{w}x{h}"));
        }
        if self.bandwidth > 0 {
            parts.push(format!("{:.1} Mbps", self.bandwidth as f64 / 1_000_000.0));
        }
        if parts.is_empty() {
            self.url.clone()
        } else {
            parts.join(", ")
        }
    }
}

/// An `#EXT-X-MEDIA` alternative rendition (separate audio, subtitles...).
#[derive(Debug, Clone, PartialEq)]
pub struct Rendition {
    pub kind: String,
    pub group_id: String,
    pub name: Option<String>,
    pub language: Option<String>,
    pub default: bool,
    pub url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct MediaPlaylist {
    pub segments: Vec<MediaSegment>,
    /// An `#EXT-X-MAP` init section (fragmented MP4), prepended to the output.
    pub init: Option<MediaSegment>,
    pub target_duration: Option<f64>,
    pub total_duration: f64,
    /// `#EXT-X-ENDLIST` seen: the playlist is complete (not live).
    pub end_list: bool,
    pub encrypted: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MediaSegment {
    pub url: String,
    pub duration: f64,
    /// (offset, length) for `#EXT-X-BYTERANGE`.
    pub byte_range: Option<(u64, u64)>,
    pub key: Option<Key>,
    pub sequence: u64,
    pub discontinuity: bool,
}

/// AES-128 full-segment encryption.
#[derive(Debug, Clone, PartialEq)]
pub struct Key {
    pub url: String,
    pub iv: [u8; 16],
}

/// Parses `text`, fetched from `base`.
pub fn parse(text: &str, base: &str) -> Result<Playlist, DownloadError> {
    let base = Url::parse(base)
        .map_err(|e| DownloadError::InvalidResponse(format!("bad playlist URL: {e}")))?;
    let mut lines = text
        .lines()
        .map(|l| l.trim().trim_start_matches('\u{feff}'))
        .filter(|l| !l.is_empty());
    if lines.next() != Some("#EXTM3U") {
        return Err(DownloadError::InvalidResponse(
            "not an HLS playlist (no #EXTM3U)".into(),
        ));
    }
    if text.contains("#EXT-X-STREAM-INF") {
        parse_master(lines, &base).map(Playlist::Master)
    } else {
        parse_media(lines, &base).map(Playlist::Media)
    }
}

fn parse_master<'a>(
    lines: impl Iterator<Item = &'a str>,
    base: &Url,
) -> Result<MasterPlaylist, DownloadError> {
    let mut master = MasterPlaylist::default();
    let mut pending: Option<HashMap<String, String>> = None;
    for line in lines {
        if let Some(attrs) = line.strip_prefix("#EXT-X-STREAM-INF:") {
            pending = Some(parse_attributes(attrs));
        } else if let Some(attrs) = line.strip_prefix("#EXT-X-MEDIA:") {
            let a = parse_attributes(attrs);
            master.renditions.push(Rendition {
                kind: a.get("TYPE").cloned().unwrap_or_default(),
                group_id: a.get("GROUP-ID").cloned().unwrap_or_default(),
                name: a.get("NAME").cloned(),
                language: a.get("LANGUAGE").cloned(),
                default: a.get("DEFAULT").is_some_and(|v| v == "YES"),
                url: a.get("URI").map(|u| resolve(base, u)),
            });
        } else if !line.starts_with('#') {
            if let Some(a) = pending.take() {
                master.variants.push(Variant {
                    url: resolve(base, line),
                    bandwidth: a.get("BANDWIDTH").and_then(|b| b.parse().ok()).unwrap_or(0),
                    resolution: a.get("RESOLUTION").and_then(|r| {
                        let (w, h) = r.split_once(['x', 'X'])?;
                        Some((w.parse().ok()?, h.parse().ok()?))
                    }),
                    codecs: a.get("CODECS").cloned(),
                    audio_group: a.get("AUDIO").cloned(),
                    name: a.get("NAME").cloned(),
                });
            }
        }
    }
    if master.variants.is_empty() {
        return Err(DownloadError::InvalidResponse(
            "master playlist has no variants".into(),
        ));
    }
    Ok(master)
}

fn parse_media<'a>(
    lines: impl Iterator<Item = &'a str>,
    base: &Url,
) -> Result<MediaPlaylist, DownloadError> {
    let mut playlist = MediaPlaylist::default();
    let mut sequence = 0u64;
    let mut duration = 0.0;
    let mut byte_range: Option<(u64, u64)> = None;
    let mut next_range_offset = 0u64;
    let mut key: Option<(String, Option<[u8; 16]>)> = None;
    let mut discontinuity = false;

    for line in lines {
        if !line.starts_with('#') {
            let segment_key = key.as_ref().map(|(url, iv)| Key {
                url: url.clone(),
                iv: iv.unwrap_or_else(|| sequence_iv(sequence)),
            });
            playlist.encrypted |= segment_key.is_some();
            playlist.segments.push(MediaSegment {
                url: resolve(base, line),
                duration,
                byte_range: byte_range.take(),
                key: segment_key,
                sequence,
                discontinuity: std::mem::take(&mut discontinuity),
            });
            playlist.total_duration += duration;
            duration = 0.0;
            sequence += 1;
        } else if let Some(v) = line.strip_prefix("#EXTINF:") {
            duration = v
                .split(',')
                .next()
                .and_then(|d| d.trim().parse().ok())
                .unwrap_or(0.0);
        } else if let Some(v) = line.strip_prefix("#EXT-X-MEDIA-SEQUENCE:") {
            sequence = v.trim().parse().unwrap_or(0);
        } else if let Some(v) = line.strip_prefix("#EXT-X-TARGETDURATION:") {
            playlist.target_duration = v.trim().parse().ok();
        } else if let Some(v) = line.strip_prefix("#EXT-X-BYTERANGE:") {
            if let Some((offset, length)) = parse_byte_range(v, next_range_offset) {
                next_range_offset = offset + length;
                byte_range = Some((offset, length));
            }
        } else if line == "#EXT-X-DISCONTINUITY" {
            discontinuity = true;
        } else if line == "#EXT-X-ENDLIST" {
            playlist.end_list = true;
        } else if let Some(v) = line.strip_prefix("#EXT-X-KEY:") {
            let a = parse_attributes(v);
            let method = a
                .get("METHOD")
                .map(|m| m.to_ascii_uppercase())
                .unwrap_or_default();
            let format = a
                .get("KEYFORMAT")
                .map(|f| f.to_ascii_lowercase())
                .unwrap_or_else(|| "identity".into());
            match method.as_str() {
                "NONE" => key = None,
                "AES-128" if format == "identity" => {
                    let uri = a.get("URI").ok_or_else(|| {
                        DownloadError::InvalidResponse("AES-128 key without URI".into())
                    })?;
                    let iv = a.get("IV").and_then(|iv| parse_iv(iv));
                    key = Some((resolve(base, uri), iv));
                }
                // SAMPLE-AES and DRM key systems need a decryption module this port does not have.
                _ => {
                    return Err(DownloadError::Unsupported(format!(
                        "HLS encryption {method} ({format})"
                    )))
                }
            }
        } else if let Some(v) = line.strip_prefix("#EXT-X-MAP:") {
            let a = parse_attributes(v);
            if let Some(uri) = a.get("URI") {
                playlist.init = Some(MediaSegment {
                    url: resolve(base, uri),
                    duration: 0.0,
                    byte_range: a.get("BYTERANGE").and_then(|r| parse_byte_range(r, 0)),
                    key: key.as_ref().map(|(url, iv)| Key {
                        url: url.clone(),
                        iv: iv.unwrap_or_else(|| sequence_iv(sequence)),
                    }),
                    sequence,
                    discontinuity: false,
                });
            }
        }
    }
    if playlist.segments.is_empty() {
        return Err(DownloadError::InvalidResponse(
            "playlist has no media segments".into(),
        ));
    }
    Ok(playlist)
}

/// Splits an attribute list on commas outside quotes: `A=1,B="x,y"`.
pub fn parse_attributes(s: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let mut key = String::new();
    let mut value = String::new();
    let mut in_value = false;
    let mut quoted = false;
    let mut finish = |key: &mut String, value: &mut String| {
        if !key.trim().is_empty() {
            map.insert(
                key.trim().to_ascii_uppercase(),
                value.trim().trim_matches('"').to_string(),
            );
        }
        key.clear();
        value.clear();
    };
    for c in s.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                value.push(c);
            }
            '=' if !in_value => in_value = true,
            ',' if !quoted => {
                finish(&mut key, &mut value);
                in_value = false;
            }
            _ if in_value => value.push(c),
            _ => key.push(c),
        }
    }
    finish(&mut key, &mut value);
    map
}

/// `length[@offset]`; without an offset the range follows the previous one.
fn parse_byte_range(s: &str, next_offset: u64) -> Option<(u64, u64)> {
    let s = s.trim().trim_matches('"');
    match s.split_once('@') {
        Some((len, off)) => Some((off.trim().parse().ok()?, len.trim().parse().ok()?)),
        None => Some((next_offset, s.parse().ok()?)),
    }
}

fn parse_iv(s: &str) -> Option<[u8; 16]> {
    let hex_str = s.trim().trim_start_matches("0x").trim_start_matches("0X");
    let bytes = hex::decode(format!("{hex_str:0>32}")).ok()?;
    bytes.try_into().ok()
}

/// The IV of a segment whose key has none: its media sequence number, big-endian.
fn sequence_iv(sequence: u64) -> [u8; 16] {
    let mut iv = [0u8; 16];
    iv[8..].copy_from_slice(&sequence.to_be_bytes());
    iv
}

fn resolve(base: &Url, reference: &str) -> String {
    let resolved = base
        .join(reference)
        .map(|u| u.to_string())
        .unwrap_or_else(|_| reference.to_string());
    // Signed playlists often carry their token in the query only; pass it on to relative links
    // that have none, as XDM does.
    match (Url::parse(&resolved), base.query()) {
        (Ok(mut u), Some(q))
            if u.query().is_none() && !reference.contains("://") && u.host() == base.host() =>
        {
            u.set_query(Some(q));
            u.to_string()
        }
        _ => resolved,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn master() {
        let text = "#EXTM3U\n\
            #EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"aud\",NAME=\"English\",DEFAULT=YES,URI=\"audio/en.m3u8\"\n\
            #EXT-X-STREAM-INF:BANDWIDTH=800000,RESOLUTION=640x360,CODECS=\"avc1.4d401e,mp4a.40.2\",AUDIO=\"aud\"\n\
            low/index.m3u8\n\
            #EXT-X-STREAM-INF:BANDWIDTH=5000000,RESOLUTION=1920x1080\n\
            https://cdn.example.com/high/index.m3u8\n";
        let Playlist::Master(m) = parse(text, "https://example.com/v/master.m3u8").unwrap() else {
            panic!()
        };
        assert_eq!(m.variants.len(), 2);
        assert_eq!(m.variants[0].url, "https://example.com/v/low/index.m3u8");
        assert_eq!(m.variants[0].resolution, Some((640, 360)));
        assert_eq!(
            m.variants[0].codecs.as_deref(),
            Some("avc1.4d401e,mp4a.40.2")
        );
        assert_eq!(m.variants[0].audio_group.as_deref(), Some("aud"));
        assert_eq!(m.variants[1].bandwidth, 5_000_000);
        assert_eq!(
            m.renditions[0].url.as_deref(),
            Some("https://example.com/v/audio/en.m3u8")
        );
        assert!(m.renditions[0].default);
    }

    #[test]
    fn media_with_key_and_ranges() {
        let text = "#EXTM3U\n#EXT-X-TARGETDURATION:10\n#EXT-X-MEDIA-SEQUENCE:7\n\
            #EXT-X-MAP:URI=\"init.mp4\"\n\
            #EXT-X-KEY:METHOD=AES-128,URI=\"key.bin\"\n\
            #EXTINF:9.5,\n#EXT-X-BYTERANGE:1000@0\nseg.m4s\n\
            #EXTINF:10,\n#EXT-X-BYTERANGE:500\nseg.m4s\n\
            #EXT-X-KEY:METHOD=AES-128,URI=\"key2.bin\",IV=0x0102\n\
            #EXT-X-DISCONTINUITY\n#EXTINF:4,\nlast.m4s\n\
            #EXT-X-KEY:METHOD=NONE\n#EXTINF:1,\nclear.m4s\n#EXT-X-ENDLIST\n";
        let Playlist::Media(p) = parse(text, "https://example.com/v/index.m3u8?token=abc").unwrap()
        else {
            panic!()
        };
        assert!(p.end_list && p.encrypted);
        assert_eq!(p.segments.len(), 4);
        assert_eq!(
            p.init.as_ref().unwrap().url,
            "https://example.com/v/init.mp4?token=abc"
        );
        assert_eq!(p.segments[0].byte_range, Some((0, 1000)));
        assert_eq!(p.segments[1].byte_range, Some((1000, 500)));
        assert_eq!(p.segments[0].key.as_ref().unwrap().iv[15], 7);
        assert_eq!(p.segments[1].key.as_ref().unwrap().iv[15], 8);
        let k = p.segments[2].key.as_ref().unwrap();
        assert_eq!(k.url, "https://example.com/v/key2.bin?token=abc");
        assert_eq!(&k.iv[14..], &[1, 2]);
        assert!(p.segments[2].discontinuity);
        assert!(p.segments[3].key.is_none());
        assert!((p.total_duration - 24.5).abs() < 1e-9);
    }

    #[test]
    fn rejects_sample_aes_and_garbage() {
        let text = "#EXTM3U\n#EXT-X-KEY:METHOD=SAMPLE-AES,URI=\"k\"\n#EXTINF:1,\na.ts\n";
        assert!(matches!(
            parse(text, "https://e.com/a.m3u8"),
            Err(DownloadError::Unsupported(_))
        ));
        assert!(parse("<html>", "https://e.com/a.m3u8").is_err());
    }

    #[test]
    fn attributes_with_quoted_commas() {
        let a = parse_attributes("BANDWIDTH=1,CODECS=\"a,b\",NAME=\"x=y\"");
        assert_eq!(a["CODECS"], "a,b");
        assert_eq!(a["NAME"], "x=y");
        assert_eq!(a["BANDWIDTH"], "1");
    }
}
