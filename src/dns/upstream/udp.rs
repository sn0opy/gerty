use std::net::SocketAddr;

use anyhow::Result;

use super::wire::same_id;
use crate::util::connected_udp;

/// We ask for at most `EDNS_PAYLOAD` bytes; anything larger arrives truncated and is
/// retried over TCP.
const MAX_RESPONSE: usize = 4096;

/// A fresh socket per query keeps the source port unpredictable, which makes spoofed answers
/// much harder to land than on a long-lived socket.
pub async fn exchange(addr: SocketAddr, query: &[u8]) -> Result<Vec<u8>> {
    let socket = connected_udp(addr).await?;
    socket.send(query).await?;
    let mut buf = Vec::with_capacity(MAX_RESPONSE);
    loop {
        buf.clear();
        socket.recv_buf(&mut buf).await?;
        if same_id(&buf, query) {
            return Ok(buf);
        }
    }
}
