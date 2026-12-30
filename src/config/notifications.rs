use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Each node reports what it saw itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NotificationsConfig {
    pub events: Vec<EventKind>,
    pub ntfy: NtfyConfig,
    pub pushover: PushoverConfig,
}

impl Default for NotificationsConfig {
    fn default() -> Self {
        Self {
            events: EventKind::ALL.to_vec(),
            ntfy: NtfyConfig::default(),
            pushover: PushoverConfig::default(),
        }
    }
}

impl NotificationsConfig {
    pub fn wants(&self, kind: EventKind) -> bool {
        self.events.contains(&kind) && (self.ntfy.enabled || self.pushover.enabled)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    NewDevice,
    Failover,
    Peer,
    PoolExhausted,
    AddressConflict,
    LoginBlocked,
}

impl EventKind {
    pub const ALL: [Self; 6] = [
        Self::NewDevice,
        Self::Failover,
        Self::Peer,
        Self::PoolExhausted,
        Self::AddressConflict,
        Self::LoginBlocked,
    ];
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct NtfyConfig {
    pub enabled: bool,
    pub server: String,
    /// Anyone who knows the topic can read it, so it should be hard to guess.
    pub topic: String,
    /// Omitted or empty: no token, a saved one is removed.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub token: String,
}

impl Default for NtfyConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            server: "https://ntfy.sh".into(),
            topic: String::new(),
            token: String::new(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct PushoverConfig {
    pub enabled: bool,
    pub app_token: String,
    pub user_key: String,
}
