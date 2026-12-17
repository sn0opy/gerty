mod allocator;
mod client;
mod counters;
mod exchange;
mod hostname;
mod interface;
mod offers;
mod reply;
mod server;
mod servers;
mod supervisor;

pub use allocator::PoolCursors;
pub use counters::MessageCounters;
pub use exchange::handle;
pub use offers::Offers;
pub use servers::{Candidate, Cluster, Service, Verdict};
pub use supervisor::{supervise, wanted_interfaces};

#[derive(Default)]
pub struct DhcpRuntime {
    pub offers: Offers,
    pub cursors: PoolCursors,
    pub messages: MessageCounters,
}
