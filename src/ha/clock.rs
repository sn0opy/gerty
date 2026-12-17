use super::PeerView;
use crate::problems::Problem;

const MAX_OFFSET_MS: i64 = 10_000;

/// Assumes the peer read its clock halfway through the round trip.
pub fn offset_ms(sent_ms: u64, received_ms: u64, peer_ms: u64) -> i64 {
    let midpoint = sent_ms.midpoint(received_ms);
    i64::try_from(peer_ms).unwrap_or(i64::MAX) - i64::try_from(midpoint).unwrap_or(i64::MAX)
}

pub fn problem(peer: &PeerView) -> Option<Problem> {
    let offset = peer.clock_offset_ms.filter(|o| o.abs() > MAX_OFFSET_MS)?;
    let name = peer.name.as_deref().unwrap_or(&peer.url);
    let direction = if offset > 0 { "ahead of" } else { "behind" };
    Some(Problem {
        source: format!("Clock of {name}"),
        message: format!(
            "{} {direction} this node's",
            describe((offset.unsigned_abs() + 500) / 1000)
        ),
    })
}

fn describe(secs: u64) -> String {
    match secs {
        0..60 => format!("{secs}s"),
        60..3600 => format!("{}m {}s", secs / 60, secs % 60),
        3600..86400 => format!("{}h {}m", secs / 3600, secs % 3600 / 60),
        _ => format!("{}d {}h", secs / 86400, secs % 86400 / 3600),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peer(clock_offset_ms: Option<i64>) -> PeerView {
        PeerView {
            url: "https://192.168.1.3:8067".into(),
            configured: false,
            name: Some("dhcp2".into()),
            role: None,
            serving: false,
            reachable: true,
            last_seen_secs: Some(1),
            last_error: None,
            in_sync: true,
            clock_offset_ms,
            services: Default::default(),
        }
    }

    #[test]
    fn offset_is_measured_against_the_middle_of_the_round_trip() {
        assert_eq!(offset_ms(1_000, 1_200, 1_100), 0);
        assert_eq!(offset_ms(1_000, 1_200, 301_100), 300_000);
        assert_eq!(offset_ms(1_000, 1_200, 100), -1_000);
    }

    #[test]
    fn only_large_offsets_are_problems() {
        assert!(problem(&peer(None)).is_none());
        assert!(problem(&peer(Some(9_000))).is_none());
        let ahead = problem(&peer(Some(312_000))).unwrap();
        assert_eq!(ahead.source, "Clock of dhcp2");
        assert!(ahead.message.starts_with("5m 12s ahead of"));
        let behind = problem(&peer(Some(-299_600))).unwrap();
        assert!(behind.message.starts_with("5m 0s behind"));
        let behind = problem(&peer(Some(-2 * 86_400_000))).unwrap();
        assert!(behind.message.starts_with("2d 0h behind"));
    }
}
