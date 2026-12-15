use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Result, anyhow, bail, ensure};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadHalf, WriteHalf};
use tokio::net::TcpStream;
use tokio::sync::oneshot;

use super::tls::TlsDialer;
use crate::util::lock;

const IDLE_TIMEOUT: Duration = Duration::from_secs(30);
/// A server that stops in the middle of a message is treated as gone.
const MESSAGE_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_PENDING: usize = 1024;

pub trait Io: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Io for T {}

pub enum Dialer {
    Tcp(SocketAddr),
    Tls(TlsDialer),
}

impl Dialer {
    async fn dial(&self) -> Result<Box<dyn Io>> {
        match self {
            Dialer::Tcp(addr) => {
                let stream = TcpStream::connect(addr).await?;
                stream.set_nodelay(true)?;
                Ok(Box::new(stream))
            }
            Dialer::Tls(tls) => tls.dial().await,
        }
    }
}

/// One long-lived TCP or TLS connection with pipelined queries (RFC 7766), redialled when the
/// server closes it.
pub struct Pipeline {
    dialer: Dialer,
    current: tokio::sync::Mutex<Option<Arc<Connection>>>,
}

impl Pipeline {
    pub fn new(dialer: Dialer) -> Self {
        Self {
            dialer,
            current: tokio::sync::Mutex::new(None),
        }
    }

    pub async fn exchange(&self, query: &[u8]) -> Result<Vec<u8>> {
        let mut reused = true;
        loop {
            let conn = {
                let mut current = self.current.lock().await;
                match current.as_ref().filter(|c| c.is_open()) {
                    Some(conn) => conn.clone(),
                    None => {
                        reused = false;
                        let conn = Connection::open(self.dialer.dial().await?);
                        *current = Some(conn.clone());
                        conn
                    }
                }
            };
            match conn.exchange(query).await {
                Ok(resp) => return Ok(resp),
                Err(_) if reused && !conn.is_open() => reused = false,
                Err(e) => return Err(e),
            }
        }
    }
}

struct Connection {
    writer: tokio::sync::Mutex<WriteHalf<Box<dyn Io>>>,
    pending: Mutex<HashMap<u16, oneshot::Sender<Vec<u8>>>>,
    open: AtomicBool,
    next_id: AtomicU16,
}

impl Connection {
    fn open(stream: Box<dyn Io>) -> Arc<Self> {
        let (reader, writer) = tokio::io::split(stream);
        let conn = Arc::new(Self {
            writer: tokio::sync::Mutex::new(writer),
            pending: Mutex::new(HashMap::new()),
            open: AtomicBool::new(true),
            next_id: AtomicU16::new(rand::random()),
        });
        tokio::spawn(read_responses(reader, conn.clone()));
        conn
    }

    fn is_open(&self) -> bool {
        self.open.load(Ordering::Relaxed)
    }

    async fn exchange(&self, query: &[u8]) -> Result<Vec<u8>> {
        ensure!(query.len() >= 2, "query too short");
        let len = u16::try_from(query.len())?;
        let (id, rx) = self.register()?;
        let _forget_on_timeout = Registered { conn: self, id };
        let mut framed = Vec::with_capacity(query.len() + 2);
        framed.extend_from_slice(&len.to_be_bytes());
        framed.extend_from_slice(&id.to_be_bytes());
        framed.extend_from_slice(&query[2..]);

        let mut writer = self.writer.lock().await;
        // A write cut short (error or cancelled caller) leaves half a frame on the stream.
        let unfinished = CloseOnDrop(self);
        tokio::time::timeout(MESSAGE_TIMEOUT, writer.write_all(&framed))
            .await
            .map_err(|_| anyhow!("upstream stopped reading"))??;
        std::mem::forget(unfinished);
        drop(writer);
        let mut resp = rx.await.map_err(|_| anyhow!("connection closed"))?;
        resp[..2].copy_from_slice(&query[..2]);
        Ok(resp)
    }

    fn register(&self) -> Result<(u16, oneshot::Receiver<Vec<u8>>)> {
        let (tx, rx) = oneshot::channel();
        let mut pending = lock(&self.pending);
        if pending.len() >= MAX_PENDING {
            bail!("too many queries waiting for this upstream");
        }
        let id = loop {
            let id = self.next_id.fetch_add(1, Ordering::Relaxed);
            if !pending.contains_key(&id) {
                break id;
            }
        };
        pending.insert(id, tx);
        Ok((id, rx))
    }

    fn close(&self) {
        self.open.store(false, Ordering::Relaxed);
        lock(&self.pending).clear();
    }
}

struct CloseOnDrop<'a>(&'a Connection);

impl Drop for CloseOnDrop<'_> {
    fn drop(&mut self) {
        self.0.close();
    }
}

struct Registered<'a> {
    conn: &'a Connection,
    id: u16,
}

impl Drop for Registered<'_> {
    fn drop(&mut self) {
        lock(&self.conn.pending).remove(&self.id);
    }
}

async fn read_responses(mut reader: ReadHalf<Box<dyn Io>>, conn: Arc<Connection>) {
    let _closed_or_idle: Result<()> = async {
        loop {
            let len = match tokio::time::timeout(IDLE_TIMEOUT, reader.read_u16()).await {
                Ok(len) => len?,
                Err(_) if lock(&conn.pending).is_empty() => return Ok(()),
                Err(_) => continue,
            };
            let mut resp = vec![0u8; usize::from(len)];
            tokio::time::timeout(MESSAGE_TIMEOUT, reader.read_exact(&mut resp)).await??;
            ensure!(resp.len() >= 2, "response too short");
            let id = u16::from_be_bytes([resp[0], resp[1]]);
            if let Some(tx) = lock(&conn.pending).remove(&id) {
                let _ = tx.send(resp);
            }
        }
    }
    .await;
    conn.close();
}
