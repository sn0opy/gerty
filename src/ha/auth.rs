use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use argon2::{Algorithm, Argon2, Params, Version};
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;

use crate::util::lock;

pub const HDR_NODE: &str = "x-gerty-node";
pub const HDR_PORT: &str = "x-gerty-port";
pub const HDR_TS: &str = "x-gerty-ts";
pub const HDR_NONCE: &str = "x-gerty-nonce";
pub const HDR_SIG: &str = "x-gerty-sig";

/// Signed messages stamped further from now than this are refused, so the replay guard only
/// has to remember signatures for twice as long.
const MAX_MESSAGE_AGE_SECS: u64 = 300;
const REPLAY_MEMORY: Duration = Duration::from_secs(2 * MAX_MESSAGE_AGE_SECS);
/// Same for every node, so all derive the same key from the same secret.
const KEY_SALT: &[u8] = b"gerty peer key v1";
const SIG_HEX_LEN: usize = 64;
/// Derived once at startup, so it can afford more than Argon2's defaults (19 MiB, 2 passes).
const KEY_MEMORY_KIB: u32 = 64 * 1024;
const KEY_PASSES: u32 = 3;

type HmacSha256 = Hmac<Sha256>;

/// The HMAC key, derived from the peer secret with Argon2. Beacons and signed requests can
/// be recorded by anyone on the LAN; the slow derivation makes guessing the secret from them
/// expensive.
#[derive(Clone)]
pub struct PeerKey([u8; 32]);

impl PeerKey {
    pub fn derive(secret: &str) -> Result<Self> {
        let mut key = [0u8; 32];
        let params = Params::new(KEY_MEMORY_KIB, KEY_PASSES, 1, Some(key.len()))
            .map_err(|e| anyhow!("peer key parameters: {e}"))?;
        Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
            .hash_password_into(secret.as_bytes(), KEY_SALT, &mut key)
            .map_err(|e| anyhow!("deriving the peer key: {e}"))?;
        Ok(Self(key))
    }

    /// Another key for `purpose`, independent of this one.
    pub fn subkey(&self, purpose: &[u8]) -> [u8; 32] {
        let mut mac = self.hmac();
        mac.update(purpose);
        mac.finalize().into_bytes().into()
    }

    fn hmac(&self) -> HmacSha256 {
        <HmacSha256 as KeyInit>::new_from_slice(&self.0).expect("HMAC accepts keys of any length")
    }

    /// Length prefixes keep the parts of one message from passing for those of another.
    fn mac(&self, parts: &[&[u8]]) -> HmacSha256 {
        let mut mac = self.hmac();
        for part in parts {
            mac.update(&(part.len() as u64).to_be_bytes());
            mac.update(part);
        }
        mac
    }
}

/// Everything a peer request signature covers besides the body.
pub struct Signed<'a> {
    pub method: &'a str,
    pub path: &'a str,
    pub ts: &'a str,
    /// Keeps two identical requests within one second apart for the replay guard.
    pub nonce: &'a str,
    /// Name and web port of the sending node.
    pub node: &'a str,
    pub port: &'a str,
}

fn request_mac(key: &PeerKey, request: &Signed, body: &[u8]) -> HmacSha256 {
    key.mac(&[
        request.method.as_bytes(),
        request.path.as_bytes(),
        request.ts.as_bytes(),
        request.nonce.as_bytes(),
        request.node.as_bytes(),
        request.port.as_bytes(),
        body,
    ])
}

/// Responses are bound to the request they answer through its signature.
fn response_mac(key: &PeerKey, request_sig: &str, body: &[u8]) -> HmacSha256 {
    key.mac(&[b"RESPONSE", request_sig.as_bytes(), body])
}

pub fn sign(key: &PeerKey, request: &Signed, body: &[u8]) -> String {
    hex::encode(request_mac(key, request, body).finalize().into_bytes())
}

pub fn verify(key: &PeerKey, request: &Signed, body: &[u8], sig: &str) -> bool {
    decode_sig(sig).is_some_and(|sig| request_mac(key, request, body).verify_slice(&sig).is_ok())
}

pub fn sign_response(key: &PeerKey, request_sig: &str, body: &[u8]) -> String {
    hex::encode(response_mac(key, request_sig, body).finalize().into_bytes())
}

pub fn verify_response(key: &PeerKey, request_sig: &str, body: &[u8], sig: &str) -> bool {
    decode_sig(sig).is_some_and(|sig| {
        response_mac(key, request_sig, body)
            .verify_slice(&sig)
            .is_ok()
    })
}

/// Only the lowercase hex `sign` produces, so that the replay guard, which compares the text,
/// cannot be passed by changing the case of a recorded signature.
fn decode_sig(sig: &str) -> Option<Vec<u8>> {
    let canonical = sig.len() == SIG_HEX_LEN
        && sig
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    canonical.then(|| hex::decode(sig).ok()).flatten()
}

pub fn is_fresh(ts: u64, now: u64) -> bool {
    ts.abs_diff(now) <= MAX_MESSAGE_AGE_SECS
}

/// Recently seen signatures, so that a recorded message works only once.
/// Only valid signatures get here, so the map grows with real peer traffic alone.
#[derive(Default)]
pub struct ReplayGuard {
    seen: Mutex<HashMap<String, Instant>>,
}

impl ReplayGuard {
    pub fn first_use(&self, sig: &str) -> bool {
        let now = Instant::now();
        let mut seen = lock(&self.seen);
        seen.retain(|_, at| now.duration_since(*at) < REPLAY_MEMORY);
        seen.insert(sig.to_string(), now).is_none()
    }
}

pub fn new_nonce() -> String {
    hex::encode(rand::random::<[u8; 16]>())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request<'a>(method: &'a str, path: &'a str, ts: &'a str, port: &'a str) -> Signed<'a> {
        Signed {
            method,
            path,
            ts,
            nonce: "n",
            node: "dhcp2",
            port,
        }
    }

    #[test]
    fn signature_roundtrip() {
        let key = PeerKey::derive("secret").unwrap();
        let other = PeerKey::derive("other").unwrap();
        let ts = "1700000000".to_string();
        let leases = request("POST", "/api/peer/leases", &ts, "8067");
        let sig = sign(&key, &leases, b"[]");
        assert!(verify(&key, &leases, b"[]", &sig));
        assert!(!verify(&other, &leases, b"[]", &sig));
        assert!(!verify(&key, &leases, b"[1]", &sig));
        let config = request("POST", "/api/peer/config", &ts, "8067");
        assert!(!verify(&key, &config, b"[]", &sig));
        let other_port = request("POST", "/api/peer/leases", &ts, "9000");
        assert!(!verify(&key, &other_port, b"[]", &sig));

        let response = sign_response(&key, &sig, b"{}");
        assert!(verify_response(&key, &sig, b"{}", &response));
        assert!(!verify_response(&key, &sig, b"{ }", &response));
        assert!(!verify_response(&other, &sig, b"{}", &response));
        assert!(!verify_response(&key, "another-request", b"{}", &response));
    }

    #[test]
    fn only_lowercase_signatures_count() {
        let key = PeerKey::derive("secret").unwrap();
        let leases = request("POST", "/api/peer/leases", "1700000000", "8067");
        let sig = sign(&key, &leases, b"[]");
        assert!(sig.chars().any(|c| c.is_ascii_lowercase()));
        assert!(!verify(&key, &leases, b"[]", &sig.to_ascii_uppercase()));
    }

    #[test]
    fn signatures_work_once() {
        let guard = ReplayGuard::default();
        assert!(guard.first_use("abc"));
        assert!(!guard.first_use("abc"));
        assert!(guard.first_use("def"));
    }
}
