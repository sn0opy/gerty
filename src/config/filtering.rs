use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FilteringConfig {
    pub enabled: bool,
    /// Unix time until which blocking is suspended on every node.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub paused_until: Option<u64>,
    pub blocking_mode: BlockingMode,
    /// TTL of blocked answers, so clients ask again soon after something is unblocked.
    pub blocked_ttl: u32,
    pub update_hours: u32,
    pub lists: Vec<FilterList>,
    pub allowlist: Vec<String>,
    pub blocklist: Vec<String>,
    pub rewrites: Vec<Rewrite>,
}

impl Default for FilteringConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            paused_until: None,
            blocking_mode: BlockingMode::default(),
            blocked_ttl: 10,
            update_hours: 24,
            lists: Vec::new(),
            allowlist: Vec::new(),
            blocklist: Vec::new(),
            rewrites: Vec::new(),
        }
    }
}

impl FilteringConfig {
    pub fn is_blocking(&self, now_secs: u64) -> bool {
        self.enabled && self.paused_until.is_none_or(|until| now_secs >= until)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BlockingMode {
    /// `0.0.0.0` / `::` for address queries, an empty answer otherwise.
    #[default]
    NullIp,
    NxDomain,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FilterList {
    pub name: String,
    pub url: String,
    #[serde(default = "enabled")]
    pub enabled: bool,
}

/// Answers `domain` (or `*.domain`) with an IP address or a CNAME target.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Rewrite {
    pub domain: String,
    pub answer: String,
}

fn enabled() -> bool {
    true
}
