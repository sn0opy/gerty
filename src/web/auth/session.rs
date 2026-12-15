use std::path::Path;

use anyhow::{Context, Result};
use axum::http::HeaderMap;
use axum::http::header::COOKIE;
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;

use crate::config::AdminConfig;
use crate::util::atomic_write;

const COOKIE_NAME: &str = "gerty_session";
pub const LIFETIME_SECS: u64 = 30 * 86_400;
const KEY_FILE: &str = "session.key";
const KEY_LEN: usize = 32;

type HmacSha256 = Hmac<Sha256>;

/// Signs login cookies. It lives in the state dir, so logins survive restarts. Tokens are
/// bound to the admin login: changing the user or password ends every session.
pub struct SessionKey([u8; KEY_LEN]);

impl SessionKey {
    pub fn load_or_create(state_dir: &Path) -> Result<Self> {
        let path = state_dir.join(KEY_FILE);
        if let Some(key) = std::fs::read(&path).ok().and_then(|b| b.try_into().ok()) {
            return Ok(Self(key));
        }
        let key: [u8; KEY_LEN] = rand::random();
        std::fs::create_dir_all(state_dir)
            .and_then(|()| atomic_write(&path, &key))
            .with_context(|| format!("writing {}", path.display()))?;
        Ok(Self(key))
    }

    pub fn issue(&self, admin: &AdminConfig, now: u64) -> String {
        let expires = now + LIFETIME_SECS;
        let sig = self.mac(admin, expires).finalize().into_bytes();
        format!("{expires}.{}", hex::encode(sig))
    }

    /// Seconds the token has left, if it is valid.
    pub fn verify(&self, admin: &AdminConfig, token: &str, now: u64) -> Option<u64> {
        let (expires, sig) = token.split_once('.')?;
        let expires: u64 = expires.parse().ok()?;
        let sig = hex::decode(sig).ok()?;
        if expires <= now || !admin.is_set() {
            return None;
        }
        self.mac(admin, expires).verify_slice(&sig).ok()?;
        Some(expires - now)
    }

    pub fn verify_request(
        &self,
        admin: &AdminConfig,
        headers: &HeaderMap,
        now: u64,
    ) -> Option<u64> {
        self.verify(admin, token(headers)?, now)
    }

    fn mac(&self, admin: &AdminConfig, expires: u64) -> HmacSha256 {
        let mut mac = <HmacSha256 as KeyInit>::new_from_slice(&self.0)
            .expect("HMAC accepts keys of any length");
        for part in [&admin.user, &admin.password] {
            mac.update(part.as_bytes());
            mac.update(b"\n");
        }
        mac.update(&expires.to_be_bytes());
        mac
    }
}

fn token(headers: &HeaderMap) -> Option<&str> {
    headers
        .get_all(COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|pair| pair.trim().strip_prefix(COOKIE_NAME)?.strip_prefix('='))
}

pub fn set_cookie(token: &str) -> String {
    format!(
        "{COOKIE_NAME}={token}; Max-Age={LIFETIME_SECS}; Path=/; HttpOnly; Secure; SameSite=Lax"
    )
}

pub fn clear_cookie() -> String {
    format!("{COOKIE_NAME}=; Max-Age=0; Path=/; HttpOnly; Secure; SameSite=Lax")
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn login(password: &str) -> AdminConfig {
        AdminConfig {
            user: "admin".into(),
            password: password.into(),
        }
    }

    #[test]
    fn tokens_expire_and_die_with_the_password() {
        let key = SessionKey([7; KEY_LEN]);
        let admin = login("$argon2id$hash");
        let token = key.issue(&admin, 1000);
        assert_eq!(key.verify(&admin, &token, 1000), Some(LIFETIME_SECS));
        assert_eq!(key.verify(&admin, &token, 1000 + LIFETIME_SECS), None);
        assert_eq!(key.verify(&login("$argon2id$other"), &token, 1000), None);
        assert_eq!(key.verify(&AdminConfig::default(), &token, 1000), None);
        assert_eq!(SessionKey([8; KEY_LEN]).verify(&admin, &token, 1000), None);

        let (_, sig) = token.split_once('.').unwrap();
        let extended = format!("{}.{sig}", 1000 + 2 * LIFETIME_SECS);
        assert_eq!(key.verify(&admin, &extended, 1000), None);
    }

    #[test]
    fn finds_the_cookie_among_others() {
        let mut headers = HeaderMap::new();
        headers.append(COOKIE, HeaderValue::from_static("theme=dark"));
        headers.append(
            COOKIE,
            HeaderValue::from_static("a=1; gerty_session=42.ab; b=2"),
        );
        assert_eq!(token(&headers), Some("42.ab"));
        assert_eq!(token(&HeaderMap::new()), None);
    }
}
