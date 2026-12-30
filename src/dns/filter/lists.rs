use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, UNIX_EPOCH};

use anyhow::{Context, Result};
use schemars::JsonSchema;
use serde::Serialize;
use sha2::{Digest, Sha256};
use tracing::{info, warn};

use super::{ListCounts, ListRules};
use crate::config::FilteringConfig;
use crate::state::AppState;
use crate::util::AtomicFile;
use crate::util::http::{USER_AGENT, read_capped};

const CACHE_DIR: &str = "filters";
const CHECK_INTERVAL: Duration = Duration::from_secs(30);
const RETRY_AFTER_FAILURE: Duration = Duration::from_secs(600);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_LIST_BYTES: usize = 64 << 20;

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct ListStatus {
    pub url: String,
    pub rules: usize,
    pub unsupported: usize,
    pub updated_at: Option<u64>,
    pub error: Option<String>,
}

/// Every node downloads the enabled lists itself and keeps a copy for restarts without internet.
pub async fn update_loop(state: Arc<AppState>) -> Result<()> {
    let cache = Arc::new(ListCache::open(
        state.config().node.state_dir.join(CACHE_DIR),
    )?);
    let client = reqwest::Client::builder()
        .timeout(DOWNLOAD_TIMEOUT)
        .user_agent(USER_AGENT)
        .https_only(true)
        .build()?;
    let mut loaded: Option<(Vec<String>, Vec<ListCounts>)> = None;
    let mut failures: HashMap<String, (Instant, String)> = HashMap::new();
    let mut forced = false;

    loop {
        let (urls, max_age) = {
            let filtering = &state.config().shared.filtering;
            let hours = u64::from(filtering.update_hours);
            (enabled_urls(filtering), Duration::from_secs(hours * 3600))
        };
        let due: Vec<&String> = urls
            .iter()
            .filter(|url| forced || is_due(&cache, &failures, url, max_age))
            .collect();

        let mut downloaded = false;
        for url in due {
            match download(&client, url, &cache.path(url)).await {
                Ok(bytes) => {
                    failures.remove(url);
                    downloaded = true;
                    info!("filter list {url} updated ({} KiB)", bytes / 1024);
                }
                Err(e) => {
                    warn!("filter list {url}: {e:#}");
                    failures.insert(url.clone(), (Instant::now(), format!("{e:#}")));
                }
            }
        }

        match &loaded {
            Some((current, counts)) if !downloaded && !forced && *current == urls => {
                if !failures.is_empty() {
                    let status = statuses(&cache, &urls, counts, &failures);
                    state.filter.set_status(status);
                }
            }
            _ => {
                let (rules, counts) = compile(cache.clone(), urls.clone()).await?;
                let status = statuses(&cache, &urls, &counts, &failures);
                info!(
                    "filtering with {} block and {} allow rules from {} lists",
                    rules.block.len(),
                    rules.allow.len(),
                    urls.len()
                );
                state.filter.install_lists(rules, status);
                loaded = Some((urls, counts));
            }
        }
        forced = false;

        tokio::select! {
            () = state.filter.refresh.notified() => forced = true,
            () = state.filter.lists_changed.notified() => {}
            () = tokio::time::sleep(CHECK_INTERVAL) => {}
        }
    }
}

fn enabled_urls(filtering: &FilteringConfig) -> Vec<String> {
    filtering
        .lists
        .iter()
        .filter(|list| list.enabled)
        .map(|list| list.url.clone())
        .collect()
}

fn is_due(
    cache: &ListCache,
    failures: &HashMap<String, (Instant, String)>,
    url: &str,
    max_age: Duration,
) -> bool {
    let stale = cache.age(url).is_none_or(|age| age >= max_age);
    let backing_off = failures
        .get(url)
        .is_some_and(|(at, _)| at.elapsed() < RETRY_AFTER_FAILURE);
    stale && !backing_off
}

/// Streams the list into the cache so it is never held in memory as a whole.
async fn download(client: &reqwest::Client, url: &str, target: &Path) -> Result<usize> {
    let mut resp = client.get(url).send().await?.error_for_status()?;
    let mut file =
        AtomicFile::create(target).with_context(|| format!("writing {}", target.display()))?;
    let total = read_capped(
        &mut resp,
        MAX_LIST_BYTES,
        |chunk| Ok(file.write_all(chunk)?),
    )
    .await
    .context("reading list")?;
    tokio::task::spawn_blocking(move || file.commit()).await??;
    Ok(total)
}

async fn compile(cache: Arc<ListCache>, urls: Vec<String>) -> Result<(ListRules, Vec<ListCounts>)> {
    tokio::task::spawn_blocking(move || {
        let total_bytes = urls.iter().map(|url| cache.size(url)).sum();
        let lists = urls.into_iter().map(|url| {
            let reader = cache.open_list(&url);
            (url, reader)
        });
        ListRules::compile(lists, total_bytes)
    })
    .await
    .context("compiling filter lists")
}

fn statuses(
    cache: &ListCache,
    urls: &[String],
    counts: &[ListCounts],
    failures: &HashMap<String, (Instant, String)>,
) -> Vec<ListStatus> {
    urls.iter()
        .enumerate()
        .map(|(i, url)| ListStatus {
            url: url.clone(),
            rules: counts.get(i).map_or(0, |c| c.rules),
            unsupported: counts.get(i).map_or(0, |c| c.unsupported),
            updated_at: cache.updated_at(url),
            error: failures.get(url).map(|(_, e)| e.clone()),
        })
        .collect()
}

struct ListCache {
    dir: PathBuf,
}

impl ListCache {
    fn open(dir: PathBuf) -> Result<Self> {
        std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
        Ok(Self { dir })
    }

    fn path(&self, url: &str) -> PathBuf {
        let digest = hex::encode(Sha256::digest(url.as_bytes()));
        self.dir.join(format!("{}.txt", &digest[..16]))
    }

    fn open_list(&self, url: &str) -> Box<dyn BufRead> {
        match File::open(self.path(url)) {
            Ok(file) => Box::new(BufReader::new(file)),
            Err(_) => Box::new(io::empty()),
        }
    }

    fn size(&self, url: &str) -> usize {
        std::fs::metadata(self.path(url)).map_or(0, |m| m.len() as usize)
    }

    fn age(&self, url: &str) -> Option<Duration> {
        std::fs::metadata(self.path(url))
            .and_then(|m| m.modified())
            .ok()?
            .elapsed()
            .ok()
    }

    fn updated_at(&self, url: &str) -> Option<u64> {
        let modified = std::fs::metadata(self.path(url))
            .and_then(|m| m.modified())
            .ok()?;
        Some(modified.duration_since(UNIX_EPOCH).ok()?.as_secs())
    }
}
