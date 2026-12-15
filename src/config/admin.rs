use anyhow::{Result, anyhow};
use argon2::Argon2;
use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use serde::{Deserialize, Serialize};

const HASH_PREFIX: &str = "$argon2";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AdminConfig {
    pub user: String,
    /// Argon2 hash. A plain password written here is replaced by its hash.
    pub password: String,
}

impl Default for AdminConfig {
    fn default() -> Self {
        Self {
            user: "admin".into(),
            password: String::new(),
        }
    }
}

impl AdminConfig {
    pub fn is_set(&self) -> bool {
        !self.password.is_empty()
    }

    /// Such a password would lock everybody out.
    pub fn has_broken_hash(&self) -> bool {
        self.password.starts_with(HASH_PREFIX)
            && !PasswordHash::new(&self.password)
                .is_ok_and(|h| h.salt.is_some() && h.hash.is_some())
    }

    /// Returns whether a plain password was replaced.
    pub fn hash_plain_password(&mut self) -> Result<bool> {
        if !self.is_set() || self.password.starts_with(HASH_PREFIX) {
            return Ok(false);
        }
        self.password = Argon2::default()
            .hash_password(self.password.as_bytes())
            .map_err(|e| anyhow!("hashing admin.password: {e}"))?
            .to_string();
        Ok(true)
    }

    pub fn verify(&self, user: &str, password: &str) -> bool {
        let Ok(hash) = PasswordHash::new(&self.password) else {
            return false;
        };
        let password_ok = Argon2::default()
            .verify_password(password.as_bytes(), &hash)
            .is_ok();
        password_ok && user == self.user
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_passwords_are_hashed_once() {
        let mut admin = AdminConfig {
            user: "admin".into(),
            password: "correct horse".into(),
        };
        assert!(admin.hash_plain_password().unwrap());
        assert!(admin.password.starts_with(HASH_PREFIX));
        let hashed = admin.password.clone();
        assert!(!admin.hash_plain_password().unwrap());
        assert_eq!(admin.password, hashed);

        assert!(admin.verify("admin", "correct horse"));
        assert!(!admin.verify("admin", "wrong"));
        assert!(!admin.verify("root", "correct horse"));
        assert!(!AdminConfig::default().verify("admin", ""));

        assert!(!admin.has_broken_hash());
        admin.password.truncate(20);
        assert!(admin.has_broken_hash());
    }
}
