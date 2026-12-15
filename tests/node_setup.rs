use std::path::{Path, PathBuf};

use gerty::config::{Config, EXAMPLE, EnvOverrides, Role};
use gerty::state::AppState;

const JOINING_NODE: &str = r#"
[node]
peers = ["https://192.168.1.2:8067"]
peer_secret = "a-long-enough-test-secret"
"#;

fn example_with_password() -> String {
    EXAMPLE.replace("password = \"\"", "password = \"change-me\"")
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("gerty-setup-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_config(dir: &Path, text: &str) -> PathBuf {
    let path = dir.join("config.toml");
    let mut config: Config = toml::from_str(text).unwrap();
    config.node.state_dir = dir.to_path_buf();
    config.save(&path).unwrap();
    path
}

fn start(path: &Path) -> Config {
    let config = Config::load(path).unwrap();
    let (state, _) = AppState::new(path.to_path_buf(), config).unwrap();
    (*state.config()).clone()
}

#[test]
fn a_joining_node_needs_only_peers_and_the_secret() {
    let dir = temp_dir("joining");
    let path = write_config(&dir, JOINING_NODE);
    let config = start(&path);

    assert_eq!(config.node.role, Role::Standby);
    assert!(!config.node.name.is_empty());
    assert_eq!(config.node.interfaces, None);
    assert!(config.shared.is_blank());
    assert_eq!(config.shared.meta.revision, 0);
    assert!(!config.shared.admin.is_set());
}

#[test]
fn the_first_node_publishes_its_file_and_hashes_the_password() {
    let dir = temp_dir("first");
    let path = write_config(&dir, &example_with_password());
    let config = start(&path);
    assert_eq!(config.shared.meta.revision, 1);
    assert!(config.shared.admin.password.starts_with("$argon2"));
    assert!(config.shared.admin.verify("admin", "change-me"));

    let saved = std::fs::read_to_string(&path).unwrap();
    assert!(!saved.contains("change-me\""));

    let restarted = start(&path);
    assert_eq!(restarted.shared.meta.revision, 1);
}

#[test]
fn hand_edits_get_a_new_revision() {
    let dir = temp_dir("edited");
    let path = write_config(&dir, EXAMPLE);
    start(&path);

    let mut config = Config::load(&path).unwrap();
    config.shared.dns.ttl = 120;
    config.save(&path).unwrap();

    let restarted = start(&path);
    assert_eq!(restarted.shared.meta.revision, 2);
    assert_eq!(restarted.shared.dns.ttl, 120);
}

#[test]
fn a_new_standby_waits_for_its_peers_instead_of_publishing() {
    let dir = temp_dir("standby");
    let mut config: Config = toml::from_str(EXAMPLE).unwrap();
    config.node.role = Role::Standby;
    config.node.peer_secret = "a-long-enough-test-secret".into();
    config.node.peers = vec!["https://192.168.1.2:8067".into()];
    let path = write_config(&dir, &toml::to_string(&config).unwrap());

    let config = start(&path);
    assert_eq!(config.shared.meta.revision, 0);
}

#[test]
fn the_environment_settings_stay_out_of_the_file() {
    let dir = temp_dir("env");
    let path = dir.join("config.toml");
    std::fs::write(
        &path,
        format!("[node]\nstate_dir = {:?}\n", dir.display().to_string()),
    )
    .unwrap();
    let env = EnvOverrides {
        peer_secret: Some("a-secret-from-the-environment".into()),
        peers: vec!["https://192.168.1.2:8067".into()],
    };
    let config = Config::load_with(&path, env).unwrap();
    let (state, _) = AppState::new(path.clone(), config).unwrap();

    let config = state.config();
    assert_eq!(config.node.peer_secret(), "a-secret-from-the-environment");
    assert_eq!(config.node.peers(), ["https://192.168.1.2:8067"]);

    let saved = std::fs::read_to_string(&path).unwrap();
    assert!(!saved.contains("a-secret-from-the-environment"));
    assert!(!saved.contains("192.168.1.2"));
}

#[test]
fn without_a_file_the_secret_from_the_environment_is_enough() {
    let dir = temp_dir("no-file");
    let path = dir.join("config.toml");
    assert!(Config::load_with(&path, EnvOverrides::default()).is_err());

    let only_peers = EnvOverrides {
        peer_secret: None,
        peers: vec!["https://192.168.1.2:8067".into()],
    };
    assert!(Config::load_with(&path, only_peers.clone()).is_err());

    let env = EnvOverrides {
        peer_secret: Some("a-secret-from-the-environment".into()),
        peers: Vec::new(),
    };
    let mut config = Config::load_with(&path, env).unwrap();
    assert_eq!(config.node.role, Role::Standby);
    assert!(config.node.joins_peers());
    config.node.state_dir = dir.clone();
    AppState::new(path.clone(), config).unwrap();
    assert!(path.exists());
}

#[test]
fn interfaces_are_a_node_setting_that_keeps_the_revision() {
    let dir = temp_dir("interfaces");
    let path = write_config(&dir, EXAMPLE);
    let config = Config::load(&path).unwrap();
    let (state, _) = AppState::new(path.clone(), config).unwrap();
    let revision = state.config().shared.meta.revision;

    state
        .update_node(|node| {
            node.interfaces = Some(vec!["eth1".into()]);
            Ok(())
        })
        .unwrap();
    assert_eq!(state.config().shared.meta.revision, revision);
    assert_eq!(gerty::dhcp::wanted_interfaces(&state.config()), ["eth1"]);
    let saved = Config::load(&path).unwrap();
    assert_eq!(saved.node.interfaces, Some(vec!["eth1".to_string()]));

    let rejected = state.update_node(|node| {
        node.interfaces = Some(vec!["bad/name".into()]);
        Ok(())
    });
    assert!(rejected.is_err());
    assert_eq!(
        state.config().node.interfaces,
        Some(vec!["eth1".to_string()])
    );
}
