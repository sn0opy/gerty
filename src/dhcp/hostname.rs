use crate::config::Config;
use crate::leases::LeaseTable;
use crate::util::sanitize_hostname;

use super::client::Client;

/// Names that clients would love to claim: browsers and Windows look them up to find proxies
/// and tunnels.
const RESERVED: [&str; 4] = ["wpad", "isatap", "localhost", "localdomain"];

/// The name to publish in DNS for this client. A reservation's name always applies; a name the
/// client picked is dropped if it is reserved, belongs to a cluster node, is configured for
/// another device, or is already in use by another active lease.
pub fn for_client(
    config: &Config,
    peer_nodes: &[String],
    leases: &LeaseTable,
    client: &Client,
    now: u64,
) -> Option<String> {
    let reservations = &config.shared.dhcp.reservations;
    if let Some(name) = reservations
        .by_mac(client.mac)
        .and_then(|r| r.hostname.clone())
    {
        return Some(name);
    }
    let name = client.hostname.as_deref()?;
    let is_node = |node: &String| sanitize_hostname(node).as_deref() == Some(name);
    let taken = RESERVED.contains(&name)
        || is_node(&config.node.name)
        || peer_nodes.iter().any(is_node)
        || reservations.by_hostname(name).is_some()
        || leases
            .with_hostname(name)
            .any(|lease| lease.is_active(now) && !client.owns(lease));
    (!taken).then(|| name.to_string())
}
