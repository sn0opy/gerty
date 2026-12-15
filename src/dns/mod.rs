mod access;
mod answers;
mod cache;
pub mod filter;
mod forwarder;
mod records;
mod resolver;
mod response;
mod server;
pub mod stats;
pub mod supervisor;
mod upstream;
pub mod zone;

pub use cache::CacheStatus;
pub use forwarder::Forwarder;
pub use records::lookup_ptr;
pub use resolver::resolve;
pub use upstream::UpstreamStatus;

/// The EDNS payload we offer clients and ask of upstreams, small enough to avoid IP fragmentation.
const EDNS_PAYLOAD: u16 = 1232;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transport {
    Udp,
    Tcp,
}
