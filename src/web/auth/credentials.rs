use std::collections::HashSet;
use std::net::IpAddr;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use axum::http::StatusCode;
use axum::http::header::RETRY_AFTER;
use axum::response::{IntoResponse, Response};
use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;

use super::lockout::Lockout;
use crate::config::AdminConfig;
use crate::notify::Notice;
use crate::state::AppState;
use crate::util::lock;

/// Argon2 is slow on purpose, so credentials are verified once and then remembered by digest.
static VERIFIED: LazyLock<Mutex<HashSet<[u8; 32]>>> = LazyLock::new(Default::default);
const MAX_VERIFIED: usize = 32;

/// Each Argon2 run takes a few MiB and some CPU; this bounds both under a flood of guesses.
static HASHING: Semaphore = Semaphore::const_new(2);
const HASHING_WAIT: Duration = Duration::from_secs(5);

static LOCKOUT: LazyLock<Mutex<Lockout>> = LazyLock::new(Default::default);

/// Checks a login against the admin config; clients guessing wrong get locked out.
pub async fn authenticate(
    state: &AppState,
    admin: AdminConfig,
    ip: IpAddr,
    user: &str,
    password: &str,
) -> Result<(), Response> {
    ensure_not_blocked(ip)?;
    let digest = digest(&admin, user, password);
    if !lock(&VERIFIED).contains(&digest) {
        let Ok(Ok(_permit)) = tokio::time::timeout(HASHING_WAIT, HASHING.acquire()).await else {
            return Err(StatusCode::SERVICE_UNAVAILABLE.into_response());
        };
        // Guesses sent in parallel passed the first check before any of them failed.
        ensure_not_blocked(ip)?;
        if !verify(admin, user, password).await {
            return Err(failed(state, ip, "wrong user or password"));
        }
        remember(digest);
    }
    lock(&LOCKOUT).succeeded(ip);
    Ok(())
}

/// Settles a bearer token check; wrong guesses count towards the same lockout as passwords.
pub fn authenticate_token(state: &AppState, ip: IpAddr, valid: bool) -> Result<(), Response> {
    ensure_not_blocked(ip)?;
    if valid {
        lock(&LOCKOUT).succeeded(ip);
        Ok(())
    } else {
        Err(failed(state, ip, "wrong token"))
    }
}

fn ensure_not_blocked(ip: IpAddr) -> Result<(), Response> {
    match lock(&LOCKOUT).blocked_for(ip, Instant::now()) {
        Some(left) => Err((
            StatusCode::TOO_MANY_REQUESTS,
            [(RETRY_AFTER, (left.as_secs() + 1).to_string())],
            "too many failed logins, try again later",
        )
            .into_response()),
        None => Ok(()),
    }
}

fn failed(state: &AppState, ip: IpAddr, reason: &'static str) -> Response {
    if lock(&LOCKOUT).failed(ip, Instant::now()) {
        state.notify(Notice::login_blocked(ip));
    }
    (StatusCode::UNAUTHORIZED, reason).into_response()
}

fn digest(admin: &AdminConfig, user: &str, password: &str) -> [u8; 32] {
    Sha256::new()
        .chain_update(&admin.password)
        .chain_update([0])
        .chain_update(user)
        .chain_update([0])
        .chain_update(password)
        .finalize()
        .into()
}

async fn verify(admin: AdminConfig, user: &str, password: &str) -> bool {
    let (user, password) = (user.to_owned(), password.to_owned());
    tokio::task::spawn_blocking(move || admin.verify(&user, &password))
        .await
        .unwrap_or(false)
}

fn remember(digest: [u8; 32]) {
    let mut verified = lock(&VERIFIED);
    if verified.len() >= MAX_VERIFIED {
        verified.clear();
    }
    verified.insert(digest);
}
