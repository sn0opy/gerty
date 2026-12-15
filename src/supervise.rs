use std::collections::HashMap;
use std::fmt::Display;
use std::hash::Hash;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use tokio::task::JoinHandle;
use tracing::{info, warn};

use crate::config::Config;
use crate::state::AppState;

const RETRY_INTERVAL: Duration = Duration::from_secs(30);

/// Aborted when dropped, so a stopped supervisor takes its tasks with it.
struct Task(JoinHandle<()>);

impl Drop for Task {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Runs one task per key `wanted` returns, restarting failed ones, as the config changes.
pub async fn follow_config<K, F, Fut>(
    state: Arc<AppState>,
    wanted: fn(&Config) -> Vec<K>,
    start: F,
) -> Result<()>
where
    K: Clone + Display + Eq + Hash + Send + 'static,
    F: Fn(Arc<AppState>, K) -> Fut,
    Fut: Future<Output = Result<()>> + Send + 'static,
{
    let mut changes = state.config_changes();
    let mut running: HashMap<K, Task> = HashMap::new();
    loop {
        let wanted = wanted(&state.config());
        running.retain(|key, task| {
            let keep = wanted.contains(key) && !task.0.is_finished();
            if !wanted.contains(key) {
                info!("{key} stopped");
                state.problems.clear(&key.to_string());
            }
            keep
        });
        for key in wanted {
            if running.contains_key(&key) {
                continue;
            }
            let label = key.to_string();
            state.problems.clear(&label);
            let task = start(state.clone(), key.clone());
            let problems_of = state.clone();
            let handle = tokio::spawn(async move {
                if let Err(e) = task.await {
                    warn!("{label}: {e:#}");
                    problems_of.problems.set(&label, format!("{e:#}"));
                }
            });
            running.insert(key, Task(handle));
        }
        tokio::select! {
            _ = tokio::time::sleep(RETRY_INTERVAL) => {}
            _ = changes.changed() => {}
        }
    }
}
