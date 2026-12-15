use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::sync::Semaphore;
use tracing::{debug, info, warn};

use super::Transport;
use super::access::is_trusted;
use super::resolver::resolve;
use crate::state::AppState;

const MAX_UDP_QUERY: usize = 4096;
/// Queries beyond this are dropped, as a busy server would; clients retry.
const MAX_UDP_IN_FLIGHT: usize = 4096;
const MAX_TCP_CONNECTIONS: usize = 512;
const TCP_IDLE_TIMEOUT: Duration = Duration::from_secs(10);
const TCP_MESSAGE_TIMEOUT: Duration = Duration::from_secs(5);
const ACCEPT_RETRY: Duration = Duration::from_millis(100);

pub async fn serve_udp(state: Arc<AppState>, addr: SocketAddr) -> Result<()> {
    let socket = UdpSocket::bind(addr)
        .await
        .with_context(|| format!("binding DNS on udp/{addr}"))?;
    let socket = Arc::new(socket);
    info!("DNS listening on udp/{addr}");

    let in_flight = Arc::new(Semaphore::new(MAX_UDP_IN_FLIGHT));
    let receivers = std::thread::available_parallelism().map_or(1, usize::from);
    let mut loops = tokio::task::JoinSet::new();
    for _ in 0..receivers {
        loops.spawn(receive_loop(
            state.clone(),
            socket.clone(),
            in_flight.clone(),
        ));
    }
    loops.join_next().await.expect("at least one receiver")?
}

async fn receive_loop(
    state: Arc<AppState>,
    socket: Arc<UdpSocket>,
    in_flight: Arc<Semaphore>,
) -> Result<()> {
    let mut buf = vec![0u8; MAX_UDP_QUERY];
    loop {
        let (len, client) = socket.recv_from(&mut buf).await?;
        let Ok(permit) = in_flight.clone().try_acquire_owned() else {
            continue;
        };
        let query = buf[..len].to_vec();
        let state = state.clone();
        let socket = socket.clone();
        tokio::spawn(async move {
            if let Some(resp) = resolve(&state, &query, client.ip(), Transport::Udp).await {
                let _ = socket.send_to(&resp, client).await;
            }
            drop(permit);
        });
    }
}

pub async fn serve_tcp(state: Arc<AppState>, addr: SocketAddr) -> Result<()> {
    let listener = TcpListener::bind(addr)
        .await
        .with_context(|| format!("binding DNS on tcp/{addr}"))?;
    info!("DNS listening on tcp/{addr}");
    let connections = Arc::new(Semaphore::new(MAX_TCP_CONNECTIONS));
    loop {
        let (stream, client) = match listener.accept().await {
            Ok(accepted) => accepted,
            // Mostly running out of file descriptors; refusing to die keeps UDP and DHCP up.
            Err(e) => {
                warn!("DNS tcp/{addr}: accept failed: {e}");
                tokio::time::sleep(ACCEPT_RETRY).await;
                continue;
            }
        };
        // Connections are scarce, so outsiders, who would only be refused, get none.
        if !is_trusted(&state.config(), client.ip()) {
            continue;
        }
        let Ok(permit) = connections.clone().try_acquire_owned() else {
            continue;
        };
        let state = state.clone();
        tokio::spawn(async move {
            if let Err(e) = serve_connection(&state, stream, client.ip()).await {
                debug!("DNS tcp connection from {client}: {e}");
            }
            drop(permit);
        });
    }
}

async fn serve_connection(state: &AppState, mut stream: TcpStream, client: IpAddr) -> Result<()> {
    loop {
        let Ok(len) = tokio::time::timeout(TCP_IDLE_TIMEOUT, stream.read_u16()).await else {
            return Ok(());
        };
        let mut query = vec![0u8; usize::from(len?)];
        tokio::time::timeout(TCP_MESSAGE_TIMEOUT, stream.read_exact(&mut query)).await??;
        let Some(resp) = resolve(state, &query, client, Transport::Tcp).await else {
            return Ok(());
        };
        let mut framed = Vec::with_capacity(resp.len() + 2);
        framed.extend_from_slice(&u16::try_from(resp.len())?.to_be_bytes());
        framed.extend_from_slice(&resp);
        tokio::time::timeout(TCP_MESSAGE_TIMEOUT, stream.write_all(&framed)).await??;
    }
}
