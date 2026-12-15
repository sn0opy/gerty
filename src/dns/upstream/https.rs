use anyhow::{Result, ensure};
use reqwest::header::{ACCEPT, CONTENT_TYPE};

use crate::util::http::read_capped;

const DNS_MESSAGE: &str = "application/dns-message";
const MAX_RESPONSE: usize = u16::MAX as usize;

/// DNS-over-HTTPS (RFC 8484); the shared client keeps HTTP/2 connections open.
pub struct Https {
    pub client: reqwest::Client,
    pub url: reqwest::Url,
}

impl Https {
    pub async fn exchange(&self, query: &[u8]) -> Result<Vec<u8>> {
        ensure!(query.len() >= 2, "query too short");
        let mut body = query.to_vec();
        body[..2].fill(0);
        let mut resp = self
            .client
            .post(self.url.clone())
            .header(CONTENT_TYPE, DNS_MESSAGE)
            .header(ACCEPT, DNS_MESSAGE)
            .body(body)
            .send()
            .await?
            .error_for_status()?;
        let mut bytes = Vec::new();
        read_capped(&mut resp, MAX_RESPONSE, |chunk| {
            bytes.extend_from_slice(chunk);
            Ok(())
        })
        .await?;
        ensure!(bytes.len() >= 2, "response too short");
        bytes[..2].copy_from_slice(&query[..2]);
        Ok(bytes)
    }
}
