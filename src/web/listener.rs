//! One port for TLS and plain HTTP: TLS connections get the app, plain ones a redirect to it.

use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::http::header::HOST;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Redirect, Response};
use axum::serve::Listener;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::server::TlsStream;
use tracing::debug;

use super::clients::{ConnectionLimit, Limited};

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const ACCEPT_RETRY: Duration = Duration::from_millis(100);
/// First byte of a TLS record carrying a handshake.
const TLS_HANDSHAKE: u8 = 0x16;
const QUEUE: usize = 64;

/// Connections handed over by `split`, ready for `axum::serve`.
pub struct Accepted<Io> {
    connections: mpsc::Receiver<(Io, SocketAddr)>,
    local: SocketAddr,
}

impl<Io> Listener for Accepted<Io>
where
    Io: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    type Io = Io;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Io, SocketAddr) {
        match self.connections.recv().await {
            Some(connection) => connection,
            None => std::future::pending().await,
        }
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        Ok(self.local)
    }
}

pub type TlsConnections = Accepted<Limited<TlsStream<TcpStream>>>;
pub type PlainConnections = Accepted<Limited<TcpStream>>;

/// Accepts on `listener` and sorts connections by their first byte. Handshakes run in their
/// own tasks so a slow client holds up nobody else.
pub fn split(
    listener: TcpListener,
    tls: Arc<ServerConfig>,
) -> io::Result<(TlsConnections, PlainConnections)> {
    let local = listener.local_addr()?;
    let (tls_tx, tls_rx) = mpsc::channel(QUEUE);
    let (plain_tx, plain_rx) = mpsc::channel(QUEUE);
    let acceptor = TlsAcceptor::from(tls);
    let limit = ConnectionLimit::default();
    tokio::spawn(async move {
        loop {
            let (stream, remote) = match listener.accept().await {
                Ok(accepted) => accepted,
                Err(e) => {
                    debug!("accepting a web connection: {e}");
                    tokio::time::sleep(ACCEPT_RETRY).await;
                    continue;
                }
            };
            let Some(slot) = limit.admit(remote.ip()) else {
                debug!("refusing a web connection from {remote}: too many open");
                continue;
            };
            let (acceptor, tls_tx, plain_tx) = (acceptor.clone(), tls_tx.clone(), plain_tx.clone());
            tokio::spawn(async move {
                let handshake = async {
                    if starts_with_tls(&stream).await? {
                        let stream = acceptor.accept(stream).await?;
                        let _ = tls_tx.send((Limited::new(stream, slot), remote)).await;
                    } else {
                        let _ = plain_tx.send((Limited::new(stream, slot), remote)).await;
                    }
                    io::Result::Ok(())
                };
                match tokio::time::timeout(HANDSHAKE_TIMEOUT, handshake).await {
                    Ok(Err(e)) => debug!("TLS handshake with {remote}: {e}"),
                    Err(_) => debug!("TLS handshake with {remote} timed out"),
                    Ok(Ok(())) => {}
                }
            });
        }
    });
    let tls = Accepted {
        connections: tls_rx,
        local,
    };
    let plain = Accepted {
        connections: plain_rx,
        local,
    };
    Ok((tls, plain))
}

async fn starts_with_tls(stream: &TcpStream) -> io::Result<bool> {
    let mut first = [0u8; 1];
    let read = stream.peek(&mut first).await?;
    Ok(read == 1 && first[0] == TLS_HANDSHAKE)
}

pub fn redirect_to_https() -> Router {
    Router::new().fallback(redirect)
}

async fn redirect(headers: HeaderMap, uri: Uri) -> Response {
    let host = headers.get(HOST).and_then(|v| v.to_str().ok());
    match host.filter(|host| is_host(host)) {
        Some(host) => {
            let path = uri.path_and_query().map_or("/", |p| p.as_str());
            Redirect::temporary(&format!("https://{host}{path}")).into_response()
        }
        None => (StatusCode::BAD_REQUEST, "use https").into_response(),
    }
}

/// A host name or address with an optional port, nothing that changes where the URL points.
fn is_host(host: &str) -> bool {
    !host.is_empty()
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '[' | ']'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redirects_only_to_plain_hosts() {
        for host in [
            "dhcp1.lan:8067",
            "192.168.1.2:8067",
            "[fe80::1]:8067",
            "gerty",
        ] {
            assert!(is_host(host), "{host}");
        }
        for host in ["", "evil.example/x", "user@evil.example", "a b"] {
            assert!(!is_host(host), "{host}");
        }
    }
}
