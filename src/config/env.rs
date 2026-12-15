use super::NodeConfig;

pub const PEER_SECRET_ENV: &str = "GERTY_PEER_SECRET";
pub const PEERS_ENV: &str = "GERTY_PEERS";

/// Node settings given as environment variables. They are never written to the config file.
#[derive(Clone, Debug, Default)]
pub struct EnvOverrides {
    pub peer_secret: Option<String>,
    pub peers: Vec<String>,
}

impl EnvOverrides {
    pub fn from_env() -> Self {
        Self {
            peer_secret: std::env::var(PEER_SECRET_ENV)
                .ok()
                .filter(|s| !s.is_empty()),
            peers: std::env::var(PEERS_ENV)
                .map(|value| parse_peers(&value))
                .unwrap_or_default(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.peer_secret.is_none() && self.peers.is_empty()
    }

    pub(super) fn apply(self, node: &mut NodeConfig) {
        node.peer_secret_from_env = self.peer_secret;
        node.peers_from_env = self.peers;
    }
}

fn parse_peers(value: &str) -> Vec<String> {
    value
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|url| !url.is_empty())
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peers_are_split_on_commas_and_spaces() {
        assert_eq!(
            parse_peers(" https://a:8067, https://b:8067\nhttps://c:8067 "),
            ["https://a:8067", "https://b:8067", "https://c:8067"]
        );
        assert!(parse_peers("").is_empty());
    }
}
