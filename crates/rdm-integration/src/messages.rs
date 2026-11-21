//! The JSON the browser extension sends and receives. Field names follow XDM's extension protocol,
//! so the XDM extension for Chrome and Firefox works unchanged.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ExtensionMessage {
    pub url: Option<String>,
    pub cookie: Option<String>,
    pub request_headers: Option<HashMap<String, Vec<String>>>,
    pub response_headers: Option<HashMap<String, Vec<serde_json::Value>>>,
    pub filename: Option<String>,
    pub file: Option<String>,
    pub method: Option<String>,
    pub user_agent: Option<String>,
    pub tab_url: Option<String>,
    pub tab_id: Option<String>,
    pub tab_title: Option<String>,
    pub referer: Option<String>,
    pub file_size: Option<i64>,
    pub mime_type: Option<String>,
    pub vid: Option<serde_json::Value>,
    pub resource_type: Option<String>,
    pub source_url: Option<String>,
    pub source_cookie: Option<String>,
    pub manifest_body: Option<String>,
}

impl ExtensionMessage {
    /// A response header's first value, case-insensitively.
    pub fn response_header(&self, name: &str) -> Option<String> {
        let headers = self.response_headers.as_ref()?;
        let (_, values) = headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name))?;
        values.first().and_then(|v| match v {
            serde_json::Value::String(s) => Some(s.clone()),
            other => other
                .as_object()
                .and_then(|o| o.values().next())
                .and_then(|v| v.as_str())
                .map(str::to_string),
        })
    }

    /// The request headers worth repeating, flattened.
    pub fn headers(&self) -> Vec<(String, String)> {
        self.request_headers
            .iter()
            .flatten()
            .flat_map(|(k, vs)| vs.iter().map(move |v| (k.clone(), v.clone())))
            .collect()
    }

    pub fn vid(&self) -> Option<String> {
        match self.vid.as_ref()? {
            serde_json::Value::String(s) => Some(s.clone()),
            serde_json::Value::Number(n) => Some(n.to_string()),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct BatchMessage {
    pub tab_url: Option<String>,
    pub tab_title: Option<String>,
    pub user_agent: Option<String>,
    pub referer: Option<String>,
    pub groups: Vec<BatchGroup>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct BatchGroup {
    pub cookie: Option<String>,
    pub items: Vec<BatchItem>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct BatchItem {
    pub url: String,
    pub filename: Option<String>,
    pub mime_type: Option<String>,
    pub file_size: Option<i64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PollRequest {
    pub client_id: Option<String>,
    pub version: u64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ShowRequest {
    pub args: Vec<String>,
}

/// What `/sync` and `/poll` answer: what to capture, and the videos found so far.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigDto {
    pub enabled: bool,
    pub file_exts: Vec<String>,
    pub blocked_hosts: Vec<String>,
    pub request_file_exts: Vec<String>,
    pub media_types: Vec<String>,
    pub matching_hosts: Vec<String>,
    pub video_list: Vec<VideoItem>,
    pub version: u64,
    pub instance_id: String,
    pub app_version: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VideoItem {
    pub id: String,
    pub text: String,
    pub info: String,
    pub tab_id: Option<String>,
    pub previewable: bool,
    pub subtitle: bool,
    pub badge: Option<String>,
    pub playlist_captured: bool,
    pub playlist_hint: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ByeDto {
    pub bye: bool,
}
