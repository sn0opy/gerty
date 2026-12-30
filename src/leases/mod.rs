mod journal;
mod store;
mod table;

use std::net::Ipv4Addr;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub use store::LeaseStore;
pub use table::LeaseTable;

use crate::mac::MacAddr;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum LeaseState {
    Active,
    Released,
    Declined,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Lease {
    pub ip: Ipv4Addr,
    pub mac: MacAddr,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "String")]
    pub client_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "String")]
    pub hostname: Option<String>,
    pub state: LeaseState,
    pub expires_at: u64,
    pub updated_at_ms: u64,
    pub updated_by: String,
}

impl Lease {
    pub fn is_active(&self, now: u64) -> bool {
        self.state == LeaseState::Active && self.expires_at > now
    }

    pub fn blocks_address(&self, now: u64) -> bool {
        self.state != LeaseState::Released && self.expires_at > now
    }

    /// Clients are identified by client-id when both sides have one, else by MAC.
    pub fn belongs_to(&self, mac: MacAddr, client_id: Option<&str>) -> bool {
        match (self.client_id.as_deref(), client_id) {
            (Some(ours), Some(theirs)) => ours == theirs,
            _ => self.mac == mac,
        }
    }

    pub fn released(self, now: u64) -> Self {
        Self {
            state: LeaseState::Released,
            expires_at: now,
            ..self
        }
    }

    fn supersedes(&self, other: &Lease) -> bool {
        (self.updated_at_ms, &self.updated_by) > (other.updated_at_ms, &other.updated_by)
    }
}
