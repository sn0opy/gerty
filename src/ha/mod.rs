pub mod auth;
pub mod client;
pub mod clock;
mod discovery;
mod failover;
mod peers;
pub mod protocol;
pub mod sync;

pub use discovery::discovery_loop;
pub use peers::{HaState, KnownNode, PeerView, peer_url};
pub use protocol::{PeerInfo, ServiceAddrs};
