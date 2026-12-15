mod limiter;
mod notice;
mod ntfy;
mod pushover;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use tokio::sync::mpsc;
use tracing::warn;

pub use notice::Notice;

use crate::config::NotificationsConfig;
use crate::state::AppState;
use crate::util::http::USER_AGENT;
use crate::util::lock;
use limiter::Limiter;

const QUEUE: usize = 64;
const SEND_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_ERROR_BYTES: usize = 512;

/// Hands events to the background sender, so callers never wait for a push service.
pub struct Notifier {
    queue: mpsc::Sender<Notice>,
    pending: Mutex<Option<mpsc::Receiver<Notice>>>,
    limiter: Mutex<Limiter>,
    client: reqwest::Client,
    pub sent: AtomicU64,
    pub failed: AtomicU64,
}

pub type Delivery = (&'static str, Result<()>);

impl Notifier {
    pub fn new() -> Result<Self> {
        let (queue, pending) = mpsc::channel(QUEUE);
        // A redirect could carry tokens to another host, or downgrade to plain HTTP.
        let client = reqwest::Client::builder()
            .timeout(SEND_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(USER_AGENT)
            .build()?;
        Ok(Self {
            queue,
            pending: Mutex::new(Some(pending)),
            limiter: Mutex::default(),
            client,
            sent: AtomicU64::new(0),
            failed: AtomicU64::new(0),
        })
    }

    /// Filters and rate-limits before queueing, so a flood of one event can't crowd out others.
    pub fn send(&self, settings: &NotificationsConfig, notice: Notice) {
        let wanted = settings.wants(notice.kind)
            && lock(&self.limiter).allows(notice.kind, &notice.key, Instant::now());
        if wanted && self.queue.try_send(notice).is_err() {
            warn!("notification queue full; dropping a notification");
        }
    }

    /// Sends through every enabled service of `settings`, whether or not they are saved yet.
    pub async fn deliver(
        &self,
        settings: &NotificationsConfig,
        title: &str,
        body: &str,
    ) -> Vec<Delivery> {
        let mut results = Vec::new();
        if settings.ntfy.enabled {
            let result = ntfy::send(&self.client, &settings.ntfy, title, body).await;
            results.push(("ntfy", result));
        }
        if settings.pushover.enabled {
            let result = pushover::send(&self.client, &settings.pushover, title, body).await;
            results.push(("Pushover", result));
        }
        results
    }
}

pub async fn send_loop(state: Arc<AppState>) -> Result<()> {
    let mut queue = lock(&state.notifier.pending)
        .take()
        .context("notifications are already being sent")?;
    while let Some(notice) = queue.recv().await {
        let config = state.config();
        let settings = &config.shared.notifications;
        let title = format!("{}: {}", config.node.name, notice.title);
        for (service, result) in state.notifier.deliver(settings, &title, &notice.body).await {
            let counter = match result {
                Ok(()) => &state.notifier.sent,
                Err(e) => {
                    warn!("notification via {service} failed: {e:#}");
                    &state.notifier.failed
                }
            };
            counter.fetch_add(1, Ordering::Relaxed);
        }
    }
    Ok(())
}

async fn ensure_success(mut resp: reqwest::Response) -> Result<()> {
    let status = resp.status();
    if status.is_success() {
        return Ok(());
    }
    let body = resp.chunk().await.ok().flatten().unwrap_or_default();
    let reason = String::from_utf8_lossy(&body[..body.len().min(MAX_ERROR_BYTES)]);
    bail!("{status}: {}", reason.trim())
}
