use std::time::Duration;

/// Settings for the HTTP client the downloaders share.
#[derive(Debug, Clone, Default)]
pub struct ClientOptions {
    /// `http://host:port`, `https://...` or `socks5://host:port`; credentials may be in the URL.
    pub proxy: Option<String>,
    /// Sent when the request does not carry the browser's own User-Agent.
    pub user_agent: Option<String>,
    /// Accept invalid TLS certificates (off by default).
    pub insecure: bool,
}

pub const DEFAULT_USER_AGENT: &str = concat!(
    "Mozilla/5.0 (compatible; RustyDownloader/",
    env!("CARGO_PKG_VERSION"),
    ")"
);

/// Builds the client every download of a session goes through, so connections are pooled.
pub fn build_client(options: &ClientOptions) -> Result<reqwest::Client, reqwest::Error> {
    let mut builder = reqwest::Client::builder()
        .user_agent(
            options
                .user_agent
                .clone()
                .unwrap_or_else(|| DEFAULT_USER_AGENT.to_string()),
        )
        .connect_timeout(Duration::from_secs(20))
        // No overall timeout: a large file takes as long as it takes. A stalled read is caught by
        // the read timeout instead.
        .read_timeout(Duration::from_secs(30))
        .pool_idle_timeout(Duration::from_secs(60))
        .redirect(reqwest::redirect::Policy::limited(15))
        .danger_accept_invalid_certs(options.insecure);
    if let Some(proxy) = options.proxy.as_deref().filter(|p| !p.trim().is_empty()) {
        builder = builder.proxy(reqwest::Proxy::all(proxy.trim())?);
    }
    builder.build()
}
