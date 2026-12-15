use std::time::Duration;

use crate::config::Role;

pub struct AlivePeer<'a> {
    pub name: &'a str,
    pub role: Role,
}

/// Hot standby: the primary always serves. A standby serves once it has been up for
/// the failover grace period, no primary is alive, and no standby with a lower name is alive.
pub fn should_serve(
    role: Role,
    name: &str,
    alive_peers: &[AlivePeer],
    uptime: Duration,
    grace: Duration,
) -> bool {
    match role {
        Role::Primary => true,
        Role::Standby => {
            let outranked = alive_peers.iter().any(|peer| match peer.role {
                Role::Primary => true,
                Role::Standby => peer.name < name,
            });
            uptime >= grace && !outranked
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GRACE: Duration = Duration::from_secs(10);
    const UP: Duration = Duration::from_secs(60);

    fn peer(name: &str, role: Role) -> AlivePeer<'_> {
        AlivePeer { name, role }
    }

    #[test]
    fn primary_always_serves() {
        assert!(should_serve(
            Role::Primary,
            "a",
            &[peer("b", Role::Primary)],
            Duration::ZERO,
            GRACE
        ));
    }

    #[test]
    fn standby_waits_for_dead_primary_and_grace_period() {
        assert!(!should_serve(
            Role::Standby,
            "b",
            &[peer("a", Role::Primary)],
            UP,
            GRACE
        ));
        assert!(should_serve(Role::Standby, "b", &[], UP, GRACE));
        assert!(!should_serve(
            Role::Standby,
            "b",
            &[],
            Duration::from_secs(1),
            GRACE
        ));
    }

    #[test]
    fn lowest_named_standby_wins() {
        assert!(should_serve(
            Role::Standby,
            "b",
            &[peer("c", Role::Standby)],
            UP,
            GRACE
        ));
        assert!(!should_serve(
            Role::Standby,
            "c",
            &[peer("b", Role::Standby)],
            UP,
            GRACE
        ));
    }
}
