use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const TOKEN_HASH_PREFIX: &str = "sha256:";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MetricsConfig {
    pub enabled: bool,
    /// SHA-256 of the token the scraper sends as `Authorization: Bearer <token>`.
    /// A plain token written here is replaced by its hash.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub token: String,
}

impl MetricsConfig {
    pub fn has_token(&self) -> bool {
        !self.token.is_empty()
    }

    /// Returns whether a plain token was replaced.
    pub fn hash_plain_token(&mut self) -> bool {
        if !self.has_token() || self.token.starts_with(TOKEN_HASH_PREFIX) {
            return false;
        }
        self.token = format!(
            "{TOKEN_HASH_PREFIX}{}",
            hex::encode(Sha256::digest(&self.token))
        );
        true
    }

    pub fn accepts(&self, token: &str) -> bool {
        self.token
            .strip_prefix(TOKEN_HASH_PREFIX)
            .and_then(|hash| hex::decode(hash).ok())
            .is_some_and(|hash| hash == Sha256::digest(token).as_slice())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_hash_of_the_token_is_kept() {
        let mut metrics = MetricsConfig {
            enabled: true,
            token: "9f2c1e7a4b8d0365".into(),
        };
        assert!(!metrics.accepts("9f2c1e7a4b8d0365"));
        assert!(metrics.hash_plain_token());
        assert!(metrics.token.starts_with(TOKEN_HASH_PREFIX));
        assert!(!metrics.hash_plain_token());
        assert!(metrics.accepts("9f2c1e7a4b8d0365"));
        assert!(!metrics.accepts("9f2c1e7a4b8d0366"));
        assert!(!MetricsConfig::default().accepts(""));
    }
}
