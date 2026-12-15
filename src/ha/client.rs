use std::time::Duration;

use anyhow::{Context, Result, ensure};
use reqwest::header::CONTENT_TYPE;
use reqwest::{Method, redirect};
use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio_rustls::rustls::ClientConfig;

use super::PeerInfo;
use super::auth::{
    HDR_NODE, HDR_NONCE, HDR_PORT, HDR_SIG, HDR_TS, PeerKey, Signed, new_nonce, sign,
    verify_response,
};
use super::protocol::{CONFIG_PATH, LEASES_PATH, MAX_BODY, STATUS_PATH};
use crate::config::SharedConfig;
use crate::leases::Lease;
use crate::util::http::read_capped;
use crate::util::now_secs;

pub struct PeerClient {
    http: reqwest::Client,
    node: String,
    port: String,
    key: PeerKey,
}

impl PeerClient {
    /// `port` is where peers reach our web server; `tls` accepts only cluster certificates.
    pub fn new(node: String, port: u16, key: PeerKey, tls: ClientConfig) -> Result<Self> {
        let http = reqwest::Client::builder()
            .tls_backend_preconfigured(tls)
            .timeout(Duration::from_secs(3))
            .connect_timeout(Duration::from_secs(2))
            .redirect(redirect::Policy::none())
            .no_gzip()
            .build()?;
        Ok(Self {
            http,
            node,
            port: port.to_string(),
            key,
        })
    }

    async fn call<T: DeserializeOwned>(
        &self,
        method: Method,
        base: &str,
        path: &str,
        body: Vec<u8>,
    ) -> Result<T> {
        let ts = now_secs().to_string();
        let nonce = new_nonce();
        let signed = Signed {
            method: method.as_str(),
            path,
            ts: &ts,
            nonce: &nonce,
            node: &self.node,
            port: &self.port,
        };
        let sig = sign(&self.key, &signed, &body);
        let url = format!("{}{path}", base.trim_end_matches('/'));
        let mut response = self
            .http
            .request(method, &url)
            .header(HDR_NODE, &self.node)
            .header(HDR_PORT, &self.port)
            .header(HDR_TS, ts)
            .header(HDR_NONCE, nonce)
            .header(HDR_SIG, &sig)
            .header(CONTENT_TYPE, "application/json")
            .body(body)
            .send()
            .await
            .with_context(|| format!("request to {url}"))?
            .error_for_status()?;
        let response_sig = response
            .headers()
            .get(HDR_SIG)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_string();
        // Nothing is trusted before the signature check, so read no more than a peer may send.
        let mut bytes = Vec::new();
        read_capped(&mut response, MAX_BODY, |chunk| {
            bytes.extend_from_slice(chunk);
            Ok(())
        })
        .await?;
        ensure!(
            verify_response(&self.key, &sig, &bytes, &response_sig),
            "{url} did not sign its answer with our peer secret"
        );
        serde_json::from_slice(&bytes).with_context(|| format!("decoding response from {url}"))
    }

    async fn get<T: DeserializeOwned>(&self, base: &str, path: &str) -> Result<T> {
        self.call(Method::GET, base, path, Vec::new()).await
    }

    async fn post<B: Serialize + ?Sized>(&self, base: &str, path: &str, body: &B) -> Result<()> {
        let body = serde_json::to_vec(body)?;
        self.call::<serde_json::Value>(Method::POST, base, path, body)
            .await
            .map(|_| ())
    }

    pub async fn status(&self, base: &str) -> Result<PeerInfo> {
        self.get(base, STATUS_PATH).await
    }

    pub async fn leases(&self, base: &str) -> Result<Vec<Lease>> {
        self.get(base, LEASES_PATH).await
    }

    pub async fn push_leases(&self, base: &str, leases: &[Lease]) -> Result<()> {
        self.post(base, LEASES_PATH, leases).await
    }

    pub async fn config(&self, base: &str) -> Result<SharedConfig> {
        self.get(base, CONFIG_PATH).await
    }

    pub async fn push_config(&self, base: &str, config: &SharedConfig) -> Result<()> {
        self.post(base, CONFIG_PATH, config).await
    }
}
