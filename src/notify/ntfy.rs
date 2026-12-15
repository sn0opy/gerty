use anyhow::Result;
use serde::Serialize;

use super::ensure_success;
use crate::config::NtfyConfig;

/// Published as JSON, so titles need no header encoding.
#[derive(Serialize)]
struct Message<'a> {
    topic: &'a str,
    title: &'a str,
    message: &'a str,
}

pub async fn send(
    client: &reqwest::Client,
    ntfy: &NtfyConfig,
    title: &str,
    body: &str,
) -> Result<()> {
    let mut req = client
        .post(ntfy.server.trim_end_matches('/'))
        .json(&Message {
            topic: &ntfy.topic,
            title,
            message: body,
        });
    if !ntfy.token.is_empty() {
        req = req.bearer_auth(&ntfy.token);
    }
    ensure_success(req.send().await.map_err(reqwest::Error::without_url)?).await
}
