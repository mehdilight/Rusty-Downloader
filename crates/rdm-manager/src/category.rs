//! User-editable download categories and the rules that pick one for a new download.
//! Port of XDM's `DownloadCategory` and `CategoryRules`.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Category {
    /// Stable key: `documents`, `video`... for the built-ins, a random id for user categories.
    pub id: String,
    pub name: String,
    /// Lowercase, dot-prefixed, e.g. `.mp4`.
    #[serde(default)]
    pub extensions: Vec<String>,
    /// Globs matched against the download URL and the page URL.
    #[serde(default)]
    pub url_patterns: Vec<String>,
    /// Globs matched against the file name.
    #[serde(default)]
    pub file_name_patterns: Vec<String>,
    /// False: any rule matching is enough. True: every non-empty kind of rule must match.
    #[serde(default)]
    pub match_all: bool,
    /// Where this category's downloads are saved.
    pub folder: PathBuf,
    /// `0xRRGGBB`; None for the theme's default.
    #[serde(default)]
    pub color: Option<u32>,
}

struct BuiltIn {
    id: &'static str,
    name: &'static str,
    extensions: &'static [&'static str],
    color: u32,
}

const BUILT_INS: &[BuiltIn] = &[
    BuiltIn {
        id: "documents",
        name: "Documents",
        extensions: &[
            ".pdf", ".docx", ".doc", ".ppt", ".pptx", ".odt", ".odf", ".xls", ".xlsx", ".epub",
            ".txt",
        ],
        color: 0x007AFF,
    },
    BuiltIn {
        id: "compressed",
        name: "Compressed",
        extensions: &[
            ".zip", ".rar", ".7z", ".gz", ".tar", ".tgz", ".tz", ".bz2", ".xz", ".zst",
        ],
        color: 0xFF9500,
    },
    BuiltIn {
        id: "music",
        name: "Music",
        extensions: &[
            ".mp3", ".aac", ".wav", ".ac3", ".flac", ".m4a", ".ogg", ".opus",
        ],
        color: 0xFF2D55,
    },
    BuiltIn {
        id: "video",
        name: "Video",
        extensions: &[
            ".ts", ".mp4", ".mkv", ".webm", ".avi", ".mov", ".m4v", ".flv", ".wmv",
        ],
        color: 0xAF52DE,
    },
    BuiltIn {
        id: "programs",
        name: "Programs",
        extensions: &[
            ".exe",
            ".msi",
            ".msix",
            ".deb",
            ".dmg",
            ".rpm",
            ".iso",
            ".pkg",
            ".sh",
            ".appimage",
            ".apk",
        ],
        color: 0x34C759,
    },
];

impl Category {
    /// The built-in categories, each in a sub-folder of `base` named after it.
    pub fn defaults(base: &Path) -> Vec<Category> {
        BUILT_INS
            .iter()
            .map(|b| Category {
                id: b.id.into(),
                name: b.name.into(),
                extensions: b.extensions.iter().map(|e| e.to_string()).collect(),
                url_patterns: Vec::new(),
                file_name_patterns: Vec::new(),
                match_all: false,
                folder: base.join(b.name),
                color: Some(b.color),
            })
            .collect()
    }

    pub fn has_extension_of(&self, file_name: &str) -> bool {
        let lower = file_name.to_lowercase();
        self.extensions.iter().any(|e| lower.ends_with(e.as_str()))
    }

    /// Parses a free-form extension list (`mp4, *.mkv; AVI`) into `.mp4`, `.mkv`, `.avi`.
    pub fn parse_extensions(raw: &str) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for e in raw.split([',', ';', ' ', '\n', '\t', '\r']) {
            let e = e.trim().trim_start_matches('*').to_lowercase();
            if e.is_empty() || e == "." {
                continue;
            }
            let e = if e.starts_with('.') {
                e
            } else {
                format!(".{e}")
            };
            if !out.contains(&e) {
                out.push(e);
            }
        }
        out
    }
}

/// How strongly a category matched: a URL rule beats a file-name rule beats an extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Tier {
    Extension,
    FileName,
    Url,
}

/// Picks the category for a download; within a tier the first in list order wins.
pub fn match_category<'a>(
    categories: &'a [Category],
    file_name: Option<&str>,
    url: Option<&str>,
    page_url: Option<&str>,
) -> Option<&'a Category> {
    let mut best: Option<(Tier, &Category)> = None;
    for c in categories {
        let Some(tier) = tier(c, file_name, url, page_url) else {
            continue;
        };
        if best.is_none_or(|(t, _)| tier > t) {
            best = Some((tier, c));
        }
    }
    best.map(|(_, c)| c)
}

fn tier(
    c: &Category,
    file_name: Option<&str>,
    url: Option<&str>,
    page_url: Option<&str>,
) -> Option<Tier> {
    let name = file_name.filter(|n| !n.trim().is_empty());
    let urls: Vec<&str> = [url, page_url].into_iter().flatten().collect();
    let ext = !c.extensions.is_empty() && name.is_some_and(|n| c.has_extension_of(n));
    let by_name = name.is_some_and(|n| c.file_name_patterns.iter().any(|p| glob_match(p, n)));
    let by_url = urls
        .iter()
        .any(|u| c.url_patterns.iter().any(|p| glob_match(p, u)));
    if c.match_all
        && ((!c.extensions.is_empty() && !ext)
            || (!c.file_name_patterns.is_empty() && !by_name)
            || (!c.url_patterns.is_empty() && !by_url))
    {
        return None;
    }
    if by_url {
        Some(Tier::Url)
    } else if by_name {
        Some(Tier::FileName)
    } else if ext {
        Some(Tier::Extension)
    } else {
        None
    }
}

/// Case-insensitive glob with `*` and `?`; a pattern without wildcards matches as a substring.
pub fn glob_match(pattern: &str, value: &str) -> bool {
    let p: Vec<char> = pattern.trim().to_lowercase().chars().collect();
    let v: Vec<char> = value.to_lowercase().chars().collect();
    if p.is_empty() {
        return false;
    }
    if !p.contains(&'*') && !p.contains(&'?') {
        let p: String = p.into_iter().collect();
        let v: String = v.into_iter().collect();
        return v.contains(&p);
    }
    let (mut pi, mut vi, mut star, mut mark) = (0usize, 0usize, None::<usize>, 0usize);
    while vi < v.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == v[vi]) {
            pi += 1;
            vi += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            pi += 1;
            mark = vi;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            vi = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs() {
        assert!(glob_match(
            "*.example.com/*",
            "https://cdn.example.com/a.zip"
        ));
        assert!(glob_match("example", "https://EXAMPLE.com"));
        assert!(glob_match("file?.bin", "file1.bin"));
        assert!(!glob_match("file?.bin", "file12.bin"));
        assert!(!glob_match("", "x"));
    }

    #[test]
    fn picks_strongest_rule() {
        let mut cats = Category::defaults(Path::new("/d"));
        assert_eq!(
            match_category(&cats, Some("a.MP4"), None, None).unwrap().id,
            "video"
        );
        assert!(match_category(&cats, Some("a.unknown"), None, None).is_none());
        cats.push(Category {
            id: "work".into(),
            name: "Work".into(),
            extensions: vec![],
            url_patterns: vec!["intranet.corp".into()],
            file_name_patterns: vec![],
            match_all: false,
            folder: "/w".into(),
            color: None,
        });
        assert_eq!(
            match_category(
                &cats,
                Some("a.pdf"),
                Some("https://intranet.corp/a.pdf"),
                None
            )
            .unwrap()
            .id,
            "work"
        );
    }

    #[test]
    fn match_all_needs_every_rule() {
        let c = Category {
            id: "x".into(),
            name: "X".into(),
            extensions: vec![".zip".into()],
            url_patterns: vec!["github.com".into()],
            file_name_patterns: vec![],
            match_all: true,
            folder: "/x".into(),
            color: None,
        };
        let cats = vec![c];
        assert!(match_category(&cats, Some("a.zip"), Some("https://other.org"), None).is_none());
        assert!(match_category(&cats, Some("a.zip"), Some("https://github.com/x"), None).is_some());
    }

    #[test]
    fn parses_extensions() {
        assert_eq!(
            Category::parse_extensions("mp4, *.mkv; AVI .mp4"),
            vec![".mp4", ".mkv", ".avi"]
        );
    }
}
