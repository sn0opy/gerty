use std::sync::{Arc, OnceLock};

use anyhow::{Context, Result, anyhow};
use rustls_platform_verifier::ConfigVerifierExt;
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_rustls::rustls::ClientConfig;
use tokio_rustls::rustls::pki_types::ServerName;

use super::bootstrap::Bootstrap;
use super::stream::Io;
use crate::config::Host;

/// DNS-over-TLS (RFC 7858), verified against the system's trusted certificates.
pub struct TlsDialer {
    pub host: Host,
    pub port: u16,
    pub bootstrap: Arc<Bootstrap>,
}

impl TlsDialer {
    pub async fn dial(&self) -> Result<Box<dyn Io>> {
        let server_name = ServerName::try_from(self.host.to_string())?;
        let ips = self.bootstrap.resolve(&self.host).await?;
        let mut last_error = anyhow!("no address for {}", self.host);
        for ip in ips {
            match TcpStream::connect((ip, self.port)).await {
                Ok(tcp) => {
                    tcp.set_nodelay(true)?;
                    let tls = connector()?
                        .connect(server_name.clone(), tcp)
                        .await
                        .with_context(|| format!("TLS handshake with {}", self.host))?;
                    return Ok(Box::new(tls));
                }
                Err(e) => last_error = e.into(),
            }
        }
        Err(last_error)
    }
}

fn connector() -> Result<TlsConnector> {
    static CONFIG: OnceLock<Result<Arc<ClientConfig>, String>> = OnceLock::new();
    CONFIG
        .get_or_init(|| {
            ClientConfig::with_platform_verifier()
                .map(Arc::new)
                .map_err(|e| e.to_string())
        })
        .clone()
        .map(TlsConnector::from)
        .map_err(|e| anyhow!("TLS setup: {e}"))
}
