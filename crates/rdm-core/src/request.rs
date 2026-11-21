use serde::{Deserialize, Serialize};

/// What to download and how to ask for it: the link and the headers the browser sent with it.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct DownloadRequest {
    pub url: String,
    /// Extra request headers (name, value), e.g. captured from the browser.
    #[serde(default)]
    pub headers: Vec<(String, String)>,
    #[serde(default)]
    pub cookie: Option<String>,
    #[serde(default)]
    pub referer: Option<String>,
    #[serde(default)]
    pub user_agent: Option<String>,
}

/// Headers never copied from a captured request: the engine sets them itself, or they describe
/// the browser's connection rather than the request.
const SKIPPED_HEADERS: &[&str] = &[
    "host",
    "range",
    "if-range",
    "accept-encoding",
    "content-length",
    "connection",
    "keep-alive",
    "transfer-encoding",
    "upgrade",
    "te",
    "trailer",
    "proxy-connection",
    "proxy-authorization",
    "cookie",
    "referer",
    "user-agent",
];

impl DownloadRequest {
    pub fn new(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            ..Default::default()
        }
    }

    /// Applies this request's headers to `builder`.
    pub fn apply(&self, mut builder: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        for (name, value) in &self.headers {
            let lower = name.to_ascii_lowercase();
            if SKIPPED_HEADERS.contains(&lower.as_str()) || lower.starts_with("sec-") {
                continue;
            }
            builder = builder.header(name, value);
        }
        if let Some(cookie) = self.cookie.as_deref().filter(|c| !c.is_empty()) {
            builder = builder.header(reqwest::header::COOKIE, cookie);
        }
        if let Some(referer) = self.referer.as_deref().filter(|r| !r.is_empty()) {
            builder = builder.header(reqwest::header::REFERER, referer);
        }
        if let Some(ua) = self.user_agent.as_deref().filter(|u| !u.is_empty()) {
            builder = builder.header(reqwest::header::USER_AGENT, ua);
        }
        // Ranges of a compressed representation would be ranges of the compressed bytes.
        builder.header(reqwest::header::ACCEPT_ENCODING, "identity")
    }
}
