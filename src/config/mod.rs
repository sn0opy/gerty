mod admin;
mod env;
mod filtering;
mod metrics;
mod node;
mod notifications;
mod reservations;
mod servers;
mod shared;
mod upstream;
mod validate;

use std::io::ErrorKind;
use std::path::Path;

use anyhow::{Context, Result};
use schemars::{JsonSchema, Schema, SchemaGenerator};
use serde::{Deserialize, Serialize};

pub use admin::AdminConfig;
pub use env::{EnvOverrides, PEER_SECRET_ENV};
pub use filtering::{BlockingMode, FilterList, FilteringConfig, Rewrite};
pub use metrics::MetricsConfig;
pub use node::{NodeConfig, Role};
pub use notifications::{EventKind, NotificationsConfig, NtfyConfig, PushoverConfig};
pub use reservations::{Reservation, Reservations};
pub use servers::Servers;
pub use shared::{DhcpConfig, DnsConfig, Meta, NtpConfig, SharedConfig, Subnet, cidr_schema};
pub use upstream::{DNS_PORT, Forward, Host, Upstream, UpstreamStrategy};
pub use validate::{MAX_BLOCKED_TTL, MAX_UPDATE_HOURS, MIN_LEASE_SECS};

use crate::util::atomic_write;

pub const EXAMPLE: &str = include_str!("../../config.example.toml");

/// `skip_serializing_if = "Option::is_none"` accepts null on input but omits it on output.
fn omit_none<T: JsonSchema>(generator: &mut SchemaGenerator) -> Schema {
    if generator.contract().is_serialize() {
        generator.subschema_for::<T>()
    } else {
        generator.subschema_for::<Option<T>>()
    }
}

/// `node` stays on this machine; `shared` is replicated to every peer.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Config {
    pub node: NodeConfig,
    #[serde(flatten)]
    pub shared: SharedConfig,
}

impl Config {
    /// Reads `path`, completed by the `GERTY_*` environment variables.
    pub fn load(path: &Path) -> Result<Self> {
        Self::load_with(path, EnvOverrides::from_env())
    }

    /// A missing file is fine when the environment says how to reach the peers,
    /// which then provide the rest.
    pub fn load_with(path: &Path, env: EnvOverrides) -> Result<Self> {
        let text = match std::fs::read_to_string(path) {
            Err(e) if e.kind() == ErrorKind::NotFound && !env.is_empty() => "[node]".into(),
            read => read.with_context(|| format!("reading config {}", path.display()))?,
        };
        let mut config =
            Self::parse(&text).with_context(|| format!("parsing config {}", path.display()))?;
        env.apply(&mut config.node);
        config.validate()?;
        Ok(config)
    }

    /// Unlike the derived `flatten`, this refuses unknown sections instead of dropping them.
    fn parse(text: &str) -> Result<Self> {
        let mut table: toml::Table = toml::from_str(text)?;
        let node = table.remove("node").context("missing [node]")?;
        Ok(Self {
            node: node.try_into()?,
            shared: table.try_into()?,
        })
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let text = toml::to_string_pretty(self).context("serializing config")?;
        atomic_write(path, text.as_bytes())
            .with_context(|| format!("writing config {}", path.display()))
    }

    pub fn validate(&self) -> Result<()> {
        self.node.validate()?;
        self.shared.validate()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn example_config_is_valid_and_roundtrips() {
        let config: Config = toml::from_str(EXAMPLE).unwrap();
        config.validate().unwrap();
        let text = toml::to_string_pretty(&config).unwrap();
        let again: Config = toml::from_str(&text).unwrap();
        assert_eq!(config.shared, again.shared);
        assert_eq!(config.node.name, again.node.name);
    }

    #[test]
    fn unknown_sections_are_refused() {
        assert!(Config::parse(EXAMPLE).is_ok());
        let typo = EXAMPLE.replace("[filtering]", "[filtring]");
        assert!(Config::parse(&typo).is_err());
        assert!(SharedConfig::from_editable_toml("[dsn]\nttl = 60").is_err());
    }
}
