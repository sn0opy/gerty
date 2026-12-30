use std::net::{IpAddr, Ipv4Addr};

use anyhow::Result;
use ipnet::Ipv4Net;
use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::util::now_ms;

use super::{
    AdminConfig, FilteringConfig, Forward, MetricsConfig, NotificationsConfig, Reservations,
    Servers, Upstream, UpstreamStrategy,
};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SharedConfig {
    pub meta: Meta,
    pub admin: AdminConfig,
    pub dhcp: DhcpConfig,
    pub dns: DnsConfig,
    pub ntp: NtpConfig,
    pub filtering: FilteringConfig,
    pub notifications: NotificationsConfig,
    pub metrics: MetricsConfig,
}

impl SharedConfig {
    /// Replaces plain secrets written into the config by their hashes; returns whether any were.
    pub fn hash_secrets(&mut self) -> Result<bool> {
        let password = self.admin.hash_plain_password()?;
        let token = self.metrics.hash_plain_token();
        Ok(password || token)
    }

    /// Identifies the content regardless of `meta`.
    pub fn fingerprint(&self) -> String {
        let content = Self {
            meta: Meta::default(),
            ..self.clone()
        };
        let json = serde_json::to_vec(&content).unwrap_or_default();
        hex::encode(Sha256::digest(json))
    }

    /// Nothing configured yet, as on a node that waits for its first sync.
    pub fn is_blank(&self) -> bool {
        self.fingerprint() == Self::default().fingerprint()
    }

    pub fn to_editable_toml(&self) -> Result<String> {
        let mut table = toml::Table::try_from(self)?;
        table.remove("meta");
        Ok(toml::to_string_pretty(&table)?)
    }

    pub fn from_editable_toml(text: &str) -> Result<Self> {
        let mut table: toml::Table = toml::from_str(text)?;
        table.remove("meta");
        Ok(table.try_into()?)
    }
}

/// Version stamp deciding which peer holds the newest shared config.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Meta {
    pub revision: u64,
    pub updated_at: u64,
    #[serde(default)]
    pub updated_by: String,
}

impl Meta {
    pub fn next(&self, node: &str) -> Self {
        Self {
            revision: self.revision.saturating_add(1),
            updated_at: now_ms().max(self.updated_at.saturating_add(1)),
            updated_by: node.to_string(),
        }
    }

    pub fn is_newer_than(&self, other: &Meta) -> bool {
        (self.revision, self.updated_at, &self.updated_by)
            > (other.revision, other.updated_at, &other.updated_by)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DhcpConfig {
    pub lease_secs: u32,
    pub subnets: Vec<Subnet>,
    pub reservations: Reservations,
}

impl Default for DhcpConfig {
    fn default() -> Self {
        Self {
            lease_secs: 3600,
            subnets: Vec::new(),
            reservations: Reservations::default(),
        }
    }
}

impl DhcpConfig {
    pub fn subnet_for(&self, ip: Ipv4Addr) -> Option<&Subnet> {
        self.subnets.iter().find(|s| s.cidr.contains(&ip))
    }
}

pub fn cidr_schema(_: &mut SchemaGenerator) -> Schema {
    json_schema!({
        "type": "string",
        "description": "IPv4 subnet in CIDR notation.",
        "examples": ["192.168.1.0/24"],
        "pattern": r"^((25[0-5]|2[0-4][0-9]|1[0-9]{2}|[1-9]?[0-9])\.){3}(25[0-5]|2[0-4][0-9]|1[0-9]{2}|[1-9]?[0-9])/(3[0-2]|[12]?[0-9])$"
    })
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Subnet {
    /// DHCP subnets must have a prefix length of at most 30.
    #[schemars(schema_with = "cidr_schema")]
    pub cidr: Ipv4Net,
    pub pool_start: Ipv4Addr,
    pub pool_end: Ipv4Addr,
    #[serde(default)]
    pub routers: Vec<Ipv4Addr>,
    #[serde(default)]
    pub dns_servers: Servers,
    #[serde(default)]
    pub ntp_servers: Servers,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(schema_with = "super::omit_none::<String>")]
    pub domain: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(schema_with = "super::omit_none::<u32>")]
    #[schemars(range(min = super::validate::MIN_LEASE_SECS))]
    pub lease_secs: Option<u32>,
}

impl Subnet {
    pub fn in_pool(&self, ip: Ipv4Addr) -> bool {
        (self.pool_start..=self.pool_end).contains(&ip)
    }

    pub fn pool_size(&self) -> u32 {
        u32::from(self.pool_end) - u32::from(self.pool_start) + 1
    }

    pub fn is_host_address(&self, ip: Ipv4Addr) -> bool {
        self.cidr.contains(&ip) && ip != self.cidr.network() && ip != self.cidr.broadcast()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct DnsConfig {
    pub domain: String,
    pub ttl: u32,
    pub upstreams: Vec<Upstream>,
    /// Also used for the upstreams of forwarded domains.
    pub upstream_strategy: UpstreamStrategy,
    /// Domains resolved by their own upstreams; the longest match wins.
    pub forwards: Vec<Forward>,
    /// Plain DNS servers used to look up the hostnames of encrypted upstreams.
    pub bootstrap: Vec<IpAddr>,
    /// 0 disables caching.
    #[schemars(range(max = super::validate::MAX_CACHE_MIB))]
    pub cache_size_mib: u32,
}

impl Default for DnsConfig {
    fn default() -> Self {
        Self {
            domain: "lan".into(),
            ttl: 60,
            upstreams: Vec::new(),
            upstream_strategy: UpstreamStrategy::default(),
            forwards: Vec::new(),
            bootstrap: vec![
                IpAddr::V4(Ipv4Addr::new(9, 9, 9, 10)),
                IpAddr::V4(Ipv4Addr::new(149, 112, 112, 10)),
            ],
            cache_size_mib: 4,
        }
    }
}

impl DnsConfig {
    pub fn all_upstreams(&self) -> impl Iterator<Item = &Upstream> {
        self.upstreams
            .iter()
            .chain(self.forwards.iter().flat_map(|f| &f.upstreams))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct NtpConfig {
    pub upstreams: Vec<String>,
    /// Each pool name contributes several of the servers it resolves to.
    pub pools: Vec<String>,
    /// Shortest poll interval; it grows towards `max_poll_secs` while the time is stable.
    #[schemars(range(min = super::validate::MIN_POLL_SECS, max = super::validate::MAX_POLL_SECS))]
    pub poll_secs: u64,
    /// Must be at least poll_secs.
    #[schemars(range(min = super::validate::MIN_POLL_SECS, max = super::validate::MAX_POLL_SECS))]
    pub max_poll_secs: u64,
}

impl Default for NtpConfig {
    fn default() -> Self {
        Self {
            upstreams: vec!["time.cloudflare.com".into()],
            pools: Vec::new(),
            poll_secs: 64,
            max_poll_secs: 1024,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, EXAMPLE};

    #[test]
    fn editable_toml_strips_meta() {
        let mut config: Config = toml::from_str(EXAMPLE).unwrap();
        config.shared.meta.revision = 7;
        let text = config.shared.to_editable_toml().unwrap();
        assert!(!text.contains("revision"));
        let parsed = SharedConfig::from_editable_toml(&text).unwrap();
        assert_eq!(parsed.dhcp, config.shared.dhcp);
        assert_eq!(parsed.meta, Meta::default());
    }

    #[test]
    fn meta_ordering() {
        let a = Meta {
            revision: 2,
            updated_at: 1,
            updated_by: "a".into(),
        };
        let b = Meta {
            revision: 1,
            updated_at: 9,
            updated_by: "b".into(),
        };
        assert!(a.is_newer_than(&b));
        assert!(!b.is_newer_than(&a));
        assert!(!a.is_newer_than(&a.clone()));
    }
}
