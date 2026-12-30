mod client;
mod scenarios;

use std::path::Path;
use std::sync::Arc;

use client::Client;

use super::spec::openapi;
use crate::config::{Config, EXAMPLE, Rewrite};
use crate::leases::{Lease, LeaseState};
use crate::state::AppState;
use crate::util::now_secs;

const SPEC: &str = "docs/openapi.json";

#[test]
fn committed_spec_is_current() {
    let expected = format!("{}\n", serde_json::to_string_pretty(&openapi()).unwrap());
    if std::fs::read_to_string(SPEC).unwrap_or_default() != expected {
        std::fs::write(SPEC, expected).unwrap();
        panic!("{SPEC} was out of date and has been regenerated, commit it");
    }
}

fn test_state(dir: &Path) -> Arc<AppState> {
    let mut config: Config = toml::from_str(EXAMPLE).unwrap();
    config.node.state_dir = dir.to_path_buf();
    config.node.peer_secret = "a local test secret".into();
    config.shared.admin.password = "test".into();
    config.shared.admin.hash_plain_password().unwrap();
    config.shared.notifications = Default::default();
    config.shared.filtering.blocklist = vec!["blocked.test".into()];
    config.shared.filtering.allowlist = vec!["allowed.test".into()];
    config.shared.filtering.rewrites = vec![Rewrite {
        domain: "rewrite.test".into(),
        answer: "192.0.2.1".into(),
    }];
    let (state, _) = AppState::new(dir.join("config.toml"), config).unwrap();
    state.commit_lease(Lease {
        ip: "192.168.1.120".parse().unwrap(),
        mac: "02:00:00:00:00:01".parse().unwrap(),
        client_id: None,
        hostname: None,
        state: LeaseState::Active,
        expires_at: now_secs() + 600,
        updated_at_ms: 0,
        updated_by: String::new(),
    });
    state
}

#[tokio::test]
async fn router_matches_contract() {
    let dir = std::env::temp_dir().join(format!("gerty-api-{}", rand::random::<u64>()));
    std::fs::create_dir(&dir).unwrap();
    let mut client = Client::new(test_state(&dir));
    scenarios::login(&mut client).await;
    scenarios::reads(&mut client).await;
    scenarios::leases_and_reservations(&mut client).await;
    scenarios::settings(&mut client).await;
    scenarios::unchanged_config(&mut client).await;
    scenarios::notifications(&mut client).await;
    scenarios::filtering(&mut client).await;
    scenarios::node(&mut client).await;
    scenarios::logout_and_lockout(&mut client).await;
    for methods in client.spec["paths"].as_object().unwrap().values() {
        for op in methods.as_object().unwrap().values() {
            let id = op["operationId"].as_str().unwrap();
            assert!(client.seen.contains(id), "missing contract case for {id}");
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}
