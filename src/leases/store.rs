use std::path::PathBuf;
use std::sync::{RwLock, RwLockReadGuard};
use std::time::Duration;

use anyhow::Result;
use tracing::warn;

use super::journal::Journal;
use super::{Lease, LeaseTable};
use crate::util::{now_ms, read, write};

const BATCH_WINDOW: Duration = Duration::from_millis(200);
const RETRY_DELAY: Duration = Duration::from_secs(5);

pub struct LeaseStore {
    table: RwLock<LeaseTable>,
    journal: Journal,
}

impl LeaseStore {
    pub fn open(path: PathBuf) -> Result<Self> {
        let (journal, records) = Journal::open(path)?;
        let mut table = LeaseTable::default();
        for lease in records {
            insert_if_newer(&mut table, lease);
        }
        Ok(Self {
            table: RwLock::new(table),
            journal,
        })
    }

    pub fn read(&self) -> RwLockReadGuard<'_, LeaseTable> {
        read(&self.table)
    }

    pub fn get(&self, ip: std::net::Ipv4Addr) -> Option<Lease> {
        self.read().get(ip).cloned()
    }

    pub fn snapshot(&self) -> Vec<Lease> {
        self.read().iter().cloned().collect()
    }

    /// Stamps a local change so it wins over every copy peers currently hold.
    pub fn commit(&self, mut lease: Lease, node: &str) -> Lease {
        let mut table = write(&self.table);
        let previous_stamp = table.get(lease.ip).map_or(0, |l| l.updated_at_ms + 1);
        lease.updated_at_ms = now_ms().max(previous_stamp);
        lease.updated_by = node.to_string();
        table.insert(lease.clone());
        drop(table);
        self.journal.record(lease.clone());
        lease
    }

    /// Returns the leases that were newer than ours.
    pub fn merge(&self, incoming: Vec<Lease>) -> Vec<Lease> {
        let mut accepted = Vec::new();
        {
            let mut table = write(&self.table);
            for lease in incoming {
                if insert_if_newer(&mut table, lease.clone()) {
                    accepted.push(lease);
                }
            }
        }
        for lease in &accepted {
            self.journal.record(lease.clone());
        }
        accepted
    }

    pub fn purge_expired(&self, now: u64, retention_secs: u64) -> usize {
        let cutoff = now.saturating_sub(retention_secs);
        let mut table = write(&self.table);
        let expired = table.expired_before(cutoff);
        expired.iter().for_each(|ip| {
            table.remove(*ip);
        });
        expired.len()
    }

    pub fn flush(&self) -> Result<()> {
        let live = self.read().len();
        self.journal.flush(live, || self.snapshot())
    }

    pub async fn persist_loop(&self) -> Result<()> {
        loop {
            self.journal.wait_for_changes().await;
            tokio::time::sleep(BATCH_WINDOW).await;
            if let Err(e) = tokio::task::block_in_place(|| self.flush()) {
                warn!("failed to persist leases: {e:#}");
                tokio::time::sleep(RETRY_DELAY).await;
            }
        }
    }
}

fn insert_if_newer(table: &mut LeaseTable, lease: Lease) -> bool {
    let newer = table
        .get(lease.ip)
        .is_none_or(|current| lease.supersedes(current));
    if newer {
        table.insert(lease);
    }
    newer
}

#[cfg(test)]
mod tests {
    use std::fs::OpenOptions;
    use std::io::Write;
    use std::net::Ipv4Addr;

    use super::*;
    use crate::leases::LeaseState;
    use crate::mac::MacAddr;

    fn temp_path(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("gerty-store-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("leases.jsonl")
    }

    fn lease(last_octet: u8, mac: u8, updated_at_ms: u64, by: &str) -> Lease {
        Lease {
            ip: Ipv4Addr::new(10, 0, 0, last_octet),
            mac: MacAddr([0, 0, 0, 0, 0, mac]),
            client_id: None,
            hostname: None,
            state: LeaseState::Active,
            expires_at: 1000,
            updated_at_ms,
            updated_by: by.into(),
        }
    }

    #[test]
    fn merge_keeps_newest() {
        let store = LeaseStore::open(temp_path("merge")).unwrap();
        let ip = Ipv4Addr::new(10, 0, 0, 5);
        store.merge(vec![lease(5, 1, 100, "a")]);
        assert!(store.merge(vec![lease(5, 2, 50, "b")]).is_empty());
        assert_eq!(store.get(ip).unwrap().mac.0[5], 1);
        assert_eq!(store.merge(vec![lease(5, 3, 150, "b")]).len(), 1);
        assert_eq!(store.get(ip).unwrap().mac.0[5], 3);
    }

    #[test]
    fn commit_always_supersedes_existing_record() {
        let store = LeaseStore::open(temp_path("commit")).unwrap();
        let future = now_ms() + 60_000;
        store.merge(vec![lease(5, 1, future, "peer")]);
        let committed = store.commit(lease(5, 2, 0, ""), "me");
        assert!(committed.updated_at_ms > future);
        assert_eq!(committed.updated_by, "me");
    }

    #[test]
    fn journal_survives_reopen_and_purge() {
        let path = temp_path("journal");
        let store = LeaseStore::open(path.clone()).unwrap();
        store.commit(lease(5, 1, 0, ""), "a");
        store.commit(lease(5, 1, 0, ""), "a");
        store.commit(lease(6, 2, 0, ""), "a");
        store.flush().unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap().lines().count(), 3);

        let reopened = LeaseStore::open(path.clone()).unwrap();
        assert_eq!(reopened.read().len(), 2);

        assert_eq!(reopened.purge_expired(1000 + 10, 5), 2);
        assert!(reopened.read().is_empty());
    }

    #[test]
    fn broken_records_cost_only_themselves() {
        let path = temp_path("torn");
        let store = LeaseStore::open(path.clone()).unwrap();
        store.commit(lease(5, 1, 0, ""), "a");
        store.flush().unwrap();
        let mut file = OpenOptions::new().append(true).open(&path).unwrap();
        file.write_all(b"\xff\xfe\n{\"ip\":\"10.0.0.6\",\"ma")
            .unwrap();

        let reopened = LeaseStore::open(path.clone()).unwrap();
        assert_eq!(reopened.read().len(), 1);
        reopened.commit(lease(7, 3, 0, ""), "a");
        reopened.flush().unwrap();
        assert_eq!(LeaseStore::open(path).unwrap().read().len(), 2);
    }
}
