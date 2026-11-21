//! File name and path helpers.

use std::path::{Path, PathBuf};

use percent_encoding::percent_decode_str;

/// Characters no file name may contain on any of the supported platforms.
const INVALID: &[char] = &['/', '\\', ':', '*', '?', '"', '<', '>', '|'];

/// Windows device names that cannot be used as a file name, whatever the extension.
const RESERVED: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Makes `name` safe to create on Windows, macOS and Linux.
pub fn sanitize_file_name(name: &str) -> String {
    let mut out: String = name
        .chars()
        .map(|c| {
            if INVALID.contains(&c) || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    // Windows drops trailing dots and spaces.
    while out.ends_with('.') || out.ends_with(' ') {
        out.pop();
    }
    let out = out.trim_start().to_string();
    let stem = out.split('.').next().unwrap_or("").to_ascii_uppercase();
    let mut out = if RESERVED.contains(&stem.as_str()) {
        format!("_{out}")
    } else {
        out
    };
    // Most file systems allow 255 bytes.
    if out.len() > 240 {
        let ext = Path::new(&out)
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_string());
        let mut cut = 240 - ext.as_ref().map(|e| e.len() + 1).unwrap_or(0);
        while !out.is_char_boundary(cut) {
            cut -= 1;
        }
        out.truncate(cut);
        if let Some(e) = ext {
            out.push('.');
            out.push_str(&e);
        }
    }
    if out.is_empty() {
        "download".to_string()
    } else {
        out
    }
}

/// The file name a `Content-Disposition` header gives, if any. Handles RFC 6266 `filename*`.
pub fn file_name_from_disposition(header: &str) -> Option<String> {
    let mut plain = None;
    for part in split_params(header) {
        let part = part.trim();
        let Some((key, value)) = part.split_once('=') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim();
        if key == "filename*" {
            // charset'lang'percent-encoded
            let mut it = value.splitn(3, '\'');
            let charset = it.next().unwrap_or("");
            let _lang = it.next();
            if let Some(encoded) = it.next() {
                let bytes: Vec<u8> = percent_decode_str(encoded.trim_matches('"')).collect();
                let decoded = if charset.eq_ignore_ascii_case("utf-8") {
                    String::from_utf8_lossy(&bytes).into_owned()
                } else {
                    bytes.iter().map(|&b| b as char).collect()
                };
                if !decoded.trim().is_empty() {
                    return Some(base_name(&decoded));
                }
            }
        } else if key == "filename" {
            let v = unquote(value);
            let v = if v.contains('%') {
                percent_decode_str(&v).decode_utf8_lossy().into_owned()
            } else {
                v
            };
            if !v.trim().is_empty() {
                plain = Some(base_name(&v));
            }
        }
    }
    plain
}

/// Splits header parameters on `;` outside quotes.
fn split_params(s: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut escaped = false;
    for c in s.chars() {
        if escaped {
            cur.push(c);
            escaped = false;
            continue;
        }
        match c {
            '\\' if quoted => {
                cur.push(c);
                escaped = true;
            }
            '"' => {
                quoted = !quoted;
                cur.push(c);
            }
            ';' if !quoted => parts.push(std::mem::take(&mut cur)),
            _ => cur.push(c),
        }
    }
    parts.push(cur);
    parts
}

fn unquote(v: &str) -> String {
    let v = v.trim();
    if v.len() >= 2 && v.starts_with('"') && v.ends_with('"') {
        v[1..v.len() - 1]
            .replace("\\\"", "\"")
            .replace("\\\\", "\\")
    } else {
        v.to_string()
    }
}

/// The last path component, whichever separator was used.
fn base_name(s: &str) -> String {
    s.rsplit(['/', '\\']).next().unwrap_or(s).trim().to_string()
}

/// The file name in a URL's path, decoded; None when the path ends with `/`.
pub fn file_name_from_url(url: &str) -> Option<String> {
    let parsed = url::Url::parse(url).ok()?;
    let last = parsed.path_segments()?.next_back()?.to_string();
    let decoded = percent_decode_str(&last)
        .decode_utf8_lossy()
        .trim()
        .to_string();
    if decoded.is_empty() {
        None
    } else {
        Some(decoded)
    }
}

/// A file extension for a MIME type, for names that have none.
pub fn extension_for_mime(mime: &str) -> Option<&'static str> {
    let essence = mime.split(';').next()?.trim().to_ascii_lowercase();
    Some(match essence.as_str() {
        "video/mp4" => "mp4",
        "video/webm" => "webm",
        "video/x-matroska" => "mkv",
        "video/mp2t" => "ts",
        "video/quicktime" => "mov",
        "video/x-flv" => "flv",
        "audio/mpeg" => "mp3",
        "audio/mp4" | "audio/x-m4a" => "m4a",
        "audio/aac" => "aac",
        "audio/ogg" => "ogg",
        "audio/wav" | "audio/x-wav" => "wav",
        "audio/flac" => "flac",
        "application/pdf" => "pdf",
        "application/zip" => "zip",
        "application/x-7z-compressed" => "7z",
        "application/x-rar-compressed" | "application/vnd.rar" => "rar",
        "application/gzip" | "application/x-gzip" => "gz",
        "application/x-xz" => "xz",
        "application/x-bzip2" => "bz2",
        "application/x-tar" => "tar",
        "application/x-msdownload" | "application/x-msdos-program" => "exe",
        "application/x-msi" => "msi",
        "application/vnd.debian.binary-package" => "deb",
        "application/x-rpm" => "rpm",
        "application/x-apple-diskimage" => "dmg",
        "application/x-iso9660-image" => "iso",
        "application/vnd.android.package-archive" => "apk",
        "application/json" => "json",
        "application/xml" | "text/xml" => "xml",
        "text/html" => "html",
        "text/plain" => "txt",
        "text/csv" => "csv",
        "image/jpeg" => "jpg",
        "image/png" => "png",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/svg+xml" => "svg",
        _ => return None,
    })
}

/// Picks the name to save a response as: the Content-Disposition name, else the URL's, with an
/// extension from the Content-Type when the name has none.
pub fn resolve_file_name(
    disposition: Option<&str>,
    final_url: &str,
    original_url: &str,
    content_type: Option<&str>,
) -> String {
    let name = disposition
        .and_then(file_name_from_disposition)
        .or_else(|| file_name_from_url(final_url))
        .or_else(|| file_name_from_url(original_url))
        .unwrap_or_else(|| "download".to_string());
    let mut name = sanitize_file_name(&name);
    if Path::new(&name).extension().is_none() {
        if let Some(ext) = content_type.and_then(extension_for_mime) {
            name.push('.');
            name.push_str(ext);
        }
    }
    name
}

/// `folder/name`, or `folder/name (1).ext`, `(2)`, ... when the name is taken.
pub fn unique_path(folder: &Path, name: &str) -> PathBuf {
    let candidate = folder.join(name);
    if !candidate.exists() {
        return candidate;
    }
    let p = Path::new(name);
    let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or(name);
    let ext = p.extension().and_then(|e| e.to_str());
    for i in 1.. {
        let n = match ext {
            Some(e) => format!("{stem} ({i}).{e}"),
            None => format!("{stem} ({i})"),
        };
        let c = folder.join(n);
        if !c.exists() {
            return c;
        }
    }
    unreachable!()
}

/// Human-readable size, e.g. `1.5 MB`.
pub fn format_bytes(bytes: u64) -> String {
    const UNITS: &[&str] = &["B", "KB", "MB", "GB", "TB"];
    let mut v = bytes as f64;
    let mut unit = 0;
    while v >= 1024.0 && unit < UNITS.len() - 1 {
        v /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{v:.1} {}", UNITS[unit])
    }
}

/// Human-readable duration, e.g. `1h 02m`, `3m 05s`, `12s`.
pub fn format_duration(secs: u64) -> String {
    let (h, m, s) = (secs / 3600, (secs % 3600) / 60, secs % 60);
    if h > 0 {
        format!("{h}h {m:02}m")
    } else if m > 0 {
        format!("{m}m {s:02}s")
    } else {
        format!("{s}s")
    }
}

/// Moves `from` to `to`, copying when they are on different file systems.
pub async fn move_file(from: &Path, to: &Path) -> std::io::Result<()> {
    match tokio::fs::rename(from, to).await {
        Ok(()) => Ok(()),
        Err(_) => {
            tokio::fs::copy(from, to).await?;
            tokio::fs::remove_file(from).await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disposition_plain_and_extended() {
        assert_eq!(
            file_name_from_disposition("attachment; filename=\"a b.zip\"").as_deref(),
            Some("a b.zip")
        );
        assert_eq!(
            file_name_from_disposition("attachment; filename=plain.txt").as_deref(),
            Some("plain.txt")
        );
        assert_eq!(
            file_name_from_disposition(
                "attachment; filename=\"fallback.txt\"; filename*=UTF-8''%E2%82%AC%20rates.txt"
            )
            .as_deref(),
            Some("€ rates.txt")
        );
        assert_eq!(
            file_name_from_disposition("attachment; filename=\"semi;colon.txt\"").as_deref(),
            Some("semi;colon.txt")
        );
        assert_eq!(
            file_name_from_disposition("attachment; filename=\"../../etc/passwd\"").as_deref(),
            Some("passwd")
        );
        assert_eq!(file_name_from_disposition("inline"), None);
    }

    #[test]
    fn url_names() {
        assert_eq!(
            file_name_from_url("https://x.org/a/b/file%20name.iso?x=1").as_deref(),
            Some("file name.iso")
        );
        assert_eq!(file_name_from_url("https://x.org/a/"), None);
    }

    #[test]
    fn sanitizes() {
        assert_eq!(sanitize_file_name("a:b*c?.txt"), "a_b_c_.txt");
        assert_eq!(sanitize_file_name("CON.txt"), "_CON.txt");
        assert_eq!(sanitize_file_name("name. "), "name");
        assert_eq!(sanitize_file_name(""), "download");
    }

    #[test]
    fn resolves_with_mime_extension() {
        assert_eq!(
            resolve_file_name(
                None,
                "https://x.org/watch",
                "https://x.org/watch",
                Some("video/mp4")
            ),
            "watch.mp4"
        );
        assert_eq!(
            resolve_file_name(None, "https://x.org/", "https://x.org/", None),
            "download"
        );
    }

    #[test]
    fn unique_names() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), b"").unwrap();
        std::fs::write(dir.path().join("a (1).txt"), b"").unwrap();
        assert_eq!(
            unique_path(dir.path(), "a.txt"),
            dir.path().join("a (2).txt")
        );
        assert_eq!(unique_path(dir.path(), "b"), dir.path().join("b"));
    }

    #[test]
    fn formats() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1536), "1.5 KB");
        assert_eq!(format_duration(3725), "1h 02m");
        assert_eq!(format_duration(65), "1m 05s");
    }
}
