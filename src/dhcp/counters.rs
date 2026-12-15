use std::sync::atomic::{AtomicU64, Ordering};

use dhcproto::v4::MessageType;

const KINDS: [MessageType; 8] = [
    MessageType::Discover,
    MessageType::Offer,
    MessageType::Request,
    MessageType::Ack,
    MessageType::Nak,
    MessageType::Decline,
    MessageType::Release,
    MessageType::Inform,
];

/// Messages received and sent since the start, by type; each type goes one way only.
#[derive(Default)]
pub struct MessageCounters([AtomicU64; KINDS.len()]);

impl MessageCounters {
    pub fn count(&self, kind: MessageType) {
        if let Some(i) = KINDS.iter().position(|k| *k == kind) {
            self.0[i].fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn get(&self) -> impl Iterator<Item = (MessageType, u64)> + '_ {
        KINDS
            .into_iter()
            .zip(&self.0)
            .map(|(kind, count)| (kind, count.load(Ordering::Relaxed)))
    }
}
