use std::fmt;
use std::net::SocketAddr;
use std::sync::Arc;

use anyhow::Result;

use super::server::serve;
use super::sync::sync_loop;
use crate::config::Config;
use crate::state::AppState;
use crate::supervise::follow_config;

#[derive(Clone, PartialEq, Eq, Hash)]
enum Task {
    Sync,
    Listen(SocketAddr),
}

impl fmt::Display for Task {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Task::Sync => write!(f, "NTP sync"),
            Task::Listen(addr) => write!(f, "NTP on {addr}"),
        }
    }
}

pub async fn supervise(state: Arc<AppState>) -> Result<()> {
    follow_config(state, wanted, |state, task| async move {
        match task {
            Task::Sync => sync_loop(state).await,
            Task::Listen(addr) => serve(state, addr).await,
        }
    })
    .await
}

fn wanted(config: &Config) -> Vec<Task> {
    let listen = &config.node.ntp_listen;
    let sync = (!listen.is_empty()).then_some(Task::Sync);
    sync.into_iter()
        .chain(listen.iter().copied().map(Task::Listen))
        .collect()
}
