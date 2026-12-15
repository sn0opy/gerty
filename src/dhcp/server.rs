use std::net::SocketAddr;
use std::sync::Arc;

use anyhow::Result;
use dhcproto::v4::{Message, Opcode};
use dhcproto::{Decodable, Encodable};
use tokio::net::UdpSocket;
use tracing::{debug, info, warn};

use super::exchange::handle;
use super::interface::{InterfaceAddrs, bind_udp};
use super::reply::{SERVER_PORT, destination};
use crate::state::AppState;

const MAX_PACKET: usize = 4096;

pub async fn serve(state: Arc<AppState>, interface: String) -> Result<()> {
    let socket = bind_udp(&interface, SERVER_PORT)?;
    let mut addrs = InterfaceAddrs::new(&interface);
    info!("DHCP listening on {interface}");

    let mut buf = vec![0u8; MAX_PACKET];
    loop {
        let (len, src) = socket.recv_from(&mut buf).await?;
        if !state.ha.serving() {
            continue;
        }
        let Some(req) = decode_request(&buf[..len], src) else {
            continue;
        };
        if let Some(reply) = handle(&state, addrs.current(), &req) {
            send_reply(&socket, &req, &reply, src).await;
        }
    }
}

fn decode_request(packet: &[u8], src: SocketAddr) -> Option<Message> {
    match Message::from_bytes(packet) {
        Ok(msg) if msg.opcode() == Opcode::BootRequest => Some(msg),
        Ok(_) => None,
        Err(e) => {
            debug!("malformed DHCP packet from {src}: {e}");
            None
        }
    }
}

async fn send_reply(socket: &UdpSocket, req: &Message, reply: &Message, src: SocketAddr) {
    let dest = destination(req, reply, src);
    let bytes = match reply.to_vec() {
        Ok(bytes) => bytes,
        Err(e) => return warn!("encoding DHCP reply: {e}"),
    };
    if let Err(e) = socket.send_to(&bytes, dest).await {
        warn!("sending DHCP reply to {dest}: {e}");
    }
}
