//! TLS for the web port, which serves the UI, the API, `/metrics` and the peer API.

mod cluster;
mod server;

use std::sync::Arc;

use tokio_rustls::rustls::crypto::{CryptoProvider, aws_lc_rs};

pub use cluster::ClusterCa;
pub use server::{ServerTls, check_files, generated_cert_path};

/// Offered by peers, who get the cluster certificate even where a node has its own.
pub const PEER_ALPN: &[u8] = b"gerty-peer";

fn provider() -> Arc<CryptoProvider> {
    Arc::new(aws_lc_rs::default_provider())
}
