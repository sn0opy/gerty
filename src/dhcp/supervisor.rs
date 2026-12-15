use std::fmt;
use std::sync::Arc;

use anyhow::Result;

use super::interface::interfaces_in;
use super::server::serve;
use crate::config::Config;
use crate::state::AppState;
use crate::supervise::follow_config;

#[derive(Clone, PartialEq, Eq, Hash)]
struct Interface(String);

impl fmt::Display for Interface {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "DHCP on {}", self.0)
    }
}

pub async fn supervise(state: Arc<AppState>) -> Result<()> {
    follow_config(
        state,
        |config| {
            wanted_interfaces(config)
                .into_iter()
                .map(Interface)
                .collect()
        },
        |state, Interface(name)| serve(state, name),
    )
    .await
}

pub fn wanted_interfaces(config: &Config) -> Vec<String> {
    match &config.node.interfaces {
        Some(names) => names.clone(),
        None => {
            let subnets: Vec<_> = config.shared.dhcp.subnets.iter().map(|s| s.cidr).collect();
            interfaces_in(&subnets)
        }
    }
}
