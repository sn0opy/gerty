use std::fs::OpenOptions;
use std::io::{ErrorKind, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use anyhow::{Context, Result};
use tokio::sync::Notify;
use tracing::warn;

use super::Lease;
use crate::util::{atomic_write, lock};

const MIN_RECORDS_BEFORE_COMPACTION: usize = 10_000;

/// Append-only lease file (one JSON record per line), rewritten from the
/// in-memory table once it holds mostly outdated records.
pub struct Journal {
    path: PathBuf,
    pending: Mutex<Vec<Lease>>,
    records_on_disk: AtomicUsize,
    changed: Notify,
}

impl Journal {
    pub fn open(path: PathBuf) -> Result<(Self, Vec<Lease>)> {
        let records = read_records(&path)?;
        let journal = Self {
            path,
            pending: Mutex::new(Vec::new()),
            records_on_disk: AtomicUsize::new(records.len()),
            changed: Notify::new(),
        };
        Ok((journal, records))
    }

    pub fn record(&self, lease: Lease) {
        lock(&self.pending).push(lease);
        self.changed.notify_one();
    }

    pub async fn wait_for_changes(&self) {
        self.changed.notified().await;
    }

    pub fn flush(&self, live_records: usize, snapshot: impl FnOnce() -> Vec<Lease>) -> Result<()> {
        let pending = std::mem::take(&mut *lock(&self.pending));
        if let Err(e) = self.append(&pending) {
            lock(&self.pending).splice(0..0, pending);
            return Err(e);
        }
        if self.needs_compaction(live_records) {
            self.rewrite(&snapshot())?;
        }
        Ok(())
    }

    fn append(&self, leases: &[Lease]) -> Result<()> {
        if leases.is_empty() {
            return Ok(());
        }
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(&self.path)
            .with_context(|| format!("opening {}", self.path.display()))?;
        file.write_all(&encode(leases)?)?;
        file.sync_data()?;
        self.records_on_disk
            .fetch_add(leases.len(), Ordering::Relaxed);
        Ok(())
    }

    fn needs_compaction(&self, live_records: usize) -> bool {
        let on_disk = self.records_on_disk.load(Ordering::Relaxed);
        on_disk > MIN_RECORDS_BEFORE_COMPACTION && on_disk > 2 * live_records
    }

    fn rewrite(&self, leases: &[Lease]) -> Result<()> {
        atomic_write(&self.path, &encode(leases)?)
            .with_context(|| format!("compacting {}", self.path.display()))?;
        self.records_on_disk.store(leases.len(), Ordering::Relaxed);
        Ok(())
    }
}

fn encode(leases: &[Lease]) -> Result<Vec<u8>> {
    let mut buf = Vec::with_capacity(leases.len() * 192);
    for lease in leases {
        serde_json::to_writer(&mut buf, lease)?;
        buf.push(b'\n');
    }
    Ok(buf)
}

fn read_records(path: &Path) -> Result<Vec<Lease>> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    let mut leases = Vec::new();
    for (number, line) in bytes
        .split(|b| *b == b'\n')
        .enumerate()
        .filter(|(_, l)| !l.trim_ascii().is_empty())
    {
        match serde_json::from_slice(line) {
            Ok(lease) => leases.push(lease),
            Err(e) => warn!(
                "{}:{}: skipping unreadable lease record: {e}",
                path.display(),
                number + 1
            ),
        }
    }
    if bytes.last().is_some_and(|b| *b != b'\n') {
        end_torn_record(path)?;
    }
    Ok(leases)
}

/// A record cut short by a crash would otherwise swallow the next one appended.
fn end_torn_record(path: &Path) -> Result<()> {
    OpenOptions::new()
        .append(true)
        .open(path)
        .and_then(|mut file| file.write_all(b"\n"))
        .with_context(|| format!("repairing {}", path.display()))
}
