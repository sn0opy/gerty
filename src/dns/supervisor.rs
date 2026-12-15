use std::fmt;
use std::net::SocketAddr;
use std::sync::Arc;

use anyhow::Result;

use super::filter::lists::update_loop;
use super::server::{serve_tcp, serve_udp};
use crate::config::Config;
use crate::state::AppState;
use crate::supervise::follow_config;

#[derive(Clone, PartialEq, Eq, Hash)]
enum Task {
    Lists,
    Listen(SocketAddr),
}

impl fmt::Display for Task {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Task::Lists => write!(f, "DNS block list updates"),
            Task::Listen(addr) => write!(f, "DNS on {addr}"),
        }
    }
}

pub async fn supervise(state: Arc<AppState>) -> Result<()> {
    follow_config(state, wanted, |state, task| async move {
        match task {
            Task::Lists => update_loop(state).await,
            Task::Listen(addr) => {
                tokio::try_join!(serve_udp(state.clone(), addr), serve_tcp(state, addr))?;
                Ok(())
            }
        }
    })
    .await
}

fn wanted(config: &Config) -> Vec<Task> {
    let listen = &config.node.dns_listen;
    let lists = (!listen.is_empty()).then_some(Task::Lists);
    lists
        .into_iter()
        .chain(listen.iter().copied().map(Task::Listen))
        .collect()
}
