use anyhow::Result;
use serde::Serialize;

use super::ensure_success;
use crate::config::PushoverConfig;

const API: &str = "https://api.pushover.net/1/messages.json";

#[derive(Serialize)]
struct Message<'a> {
    token: &'a str,
    user: &'a str,
    title: &'a str,
    message: &'a str,
}

pub async fn send(
    client: &reqwest::Client,
    pushover: &PushoverConfig,
    title: &str,
    body: &str,
) -> Result<()> {
    let message = Message {
        token: &pushover.app_token,
        user: &pushover.user_key,
        title,
        message: body,
    };
    ensure_success(client.post(API).json(&message).send().await?).await
}
