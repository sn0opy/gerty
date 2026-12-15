use std::collections::HashMap;
use std::io;
use std::net::IpAddr;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, ready};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::time::{Instant, Sleep, sleep};

use crate::util::{client_prefix, lock};

/// Idle connections cost a file descriptor each, which DNS and DHCP need too.
const MAX_CONNECTIONS: usize = 256;
const MAX_PER_CLIENT: usize = 32;
/// Without it, a client that opens connections and goes quiet keeps its slots forever.
const IDLE_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Clone, Default)]
pub struct ConnectionLimit(Arc<Mutex<Open>>);

#[derive(Default)]
struct Open {
    total: usize,
    per_client: HashMap<IpAddr, usize>,
}

impl ConnectionLimit {
    /// A slot for a new connection from `ip`, held until the connection is dropped.
    pub fn admit(&self, ip: IpAddr) -> Option<Slot> {
        let client = client_prefix(ip);
        let mut open = lock(&self.0);
        let of_client = open.per_client.get(&client).copied().unwrap_or(0);
        if open.total >= MAX_CONNECTIONS || of_client >= MAX_PER_CLIENT {
            return None;
        }
        open.total += 1;
        open.per_client.insert(client, of_client + 1);
        Some(Slot {
            limit: self.clone(),
            client,
        })
    }
}

pub struct Slot {
    limit: ConnectionLimit,
    client: IpAddr,
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut open = lock(&self.limit.0);
        open.total -= 1;
        if let Some(count) = open.per_client.get_mut(&self.client) {
            *count -= 1;
            if *count == 0 {
                open.per_client.remove(&self.client);
            }
        }
    }
}

/// A connection that gives its slot back when it closes, and is closed when idle.
pub struct Limited<Io> {
    io: Io,
    idle: Pin<Box<Sleep>>,
    _slot: Slot,
}

impl<Io> Limited<Io> {
    pub fn new(io: Io, slot: Slot) -> Self {
        Self {
            io,
            idle: Box::pin(sleep(IDLE_TIMEOUT)),
            _slot: slot,
        }
    }

    fn track<T>(&mut self, cx: &mut Context<'_>, poll: Poll<io::Result<T>>) -> Poll<io::Result<T>> {
        if poll.is_ready() {
            self.idle.as_mut().reset(Instant::now() + IDLE_TIMEOUT);
            return poll;
        }
        ready!(self.idle.as_mut().poll(cx));
        Poll::Ready(Err(io::ErrorKind::TimedOut.into()))
    }
}

impl<Io: AsyncRead + Unpin> AsyncRead for Limited<Io> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let poll = Pin::new(&mut self.io).poll_read(cx, buf);
        self.track(cx, poll)
    }
}

impl<Io: AsyncWrite + Unpin> AsyncWrite for Limited<Io> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let poll = Pin::new(&mut self.io).poll_write(cx, buf);
        self.track(cx, poll)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        let poll = Pin::new(&mut self.io).poll_write_vectored(cx, bufs);
        self.track(cx, poll)
    }

    fn is_write_vectored(&self) -> bool {
        self.io.is_write_vectored()
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connections_are_capped_per_client() {
        let limit = ConnectionLimit::default();
        let ip: IpAddr = "2001:db8::1".parse().unwrap();
        let neighbour: IpAddr = "2001:db8::2".parse().unwrap();
        let mut slots: Vec<Slot> = (0..MAX_PER_CLIENT - 1)
            .map(|_| limit.admit(ip).unwrap())
            .collect();
        slots.push(limit.admit(neighbour).unwrap());
        assert!(limit.admit(ip).is_none());
        assert!(limit.admit("2001:db8:1::1".parse().unwrap()).is_some());
        slots.pop();
        assert!(limit.admit(ip).is_some());
        drop(slots);
        assert_eq!(lock(&limit.0).total, 0);
        assert!(lock(&limit.0).per_client.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn idle_connections_are_closed() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let limit = ConnectionLimit::default();
        let (ours, mut theirs) = tokio::io::duplex(64);
        let mut conn = Limited::new(ours, limit.admit("192.0.2.7".parse().unwrap()).unwrap());
        let mut buf = [0; 8];
        theirs.write_all(b"hi").await.unwrap();
        tokio::time::advance(IDLE_TIMEOUT - Duration::from_secs(1)).await;
        assert_eq!(conn.read(&mut buf).await.unwrap(), 2);
        tokio::time::advance(IDLE_TIMEOUT - Duration::from_secs(1)).await;
        theirs.write_all(b"hi").await.unwrap();
        assert_eq!(conn.read(&mut buf).await.unwrap(), 2);
        let err = conn.read(&mut buf).await.unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
    }
}
