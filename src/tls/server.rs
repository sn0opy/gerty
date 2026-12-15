use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result, ensure};
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::rustls::pki_types::pem::PemObject;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio_rustls::rustls::server::{ClientHello, ResolvesServerCert};
use tokio_rustls::rustls::sign::CertifiedKey;
use tokio_rustls::rustls::version::TLS13;
use tracing::{info, warn};

use super::cluster::{ClusterCa, generate_key, leaf_params};
use super::{PEER_ALPN, provider};
use crate::config::NodeConfig;
use crate::util::{atomic_write, read, write};

const CERT_FILE: &str = "tls-cert.pem";
const KEY_FILE: &str = "tls-key.pem";
const RELOAD_INTERVAL: Duration = Duration::from_secs(60);

pub struct ServerTls {
    pub config: Arc<ServerConfig>,
    resolver: Arc<CertResolver>,
    own_files: Option<(PathBuf, PathBuf)>,
}

impl ServerTls {
    pub fn new(node: &NodeConfig, ca: Option<&ClusterCa>) -> Result<Self> {
        let own_files = node.tls_cert.clone().zip(node.tls_key.clone());
        let own = own_files
            .as_ref()
            .map(|(cert, key)| load(cert, key))
            .transpose()?;
        let resolver = Arc::new(CertResolver {
            node: node_cert(&node.state_dir, &node.name, ca)?,
            own: RwLock::new(own),
        });
        let mut config = ServerConfig::builder_with_provider(provider())
            .with_protocol_versions(&[&TLS13])?
            .with_no_client_auth()
            .with_cert_resolver(resolver.clone());
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        Ok(Self {
            config: Arc::new(config),
            resolver,
            own_files,
        })
    }

    /// Picks up renewed certificates, e.g. from certbot, without a restart.
    pub fn reload_loop(&self) -> Option<impl Future<Output = Result<()>> + use<>> {
        let (cert, key) = self.own_files.clone()?;
        Some(reload_loop(self.resolver.clone(), cert, key))
    }
}

/// Peers get the node certificate, which they can check; everybody else the configured one,
/// if there is one.
#[derive(Debug)]
struct CertResolver {
    node: Arc<CertifiedKey>,
    own: RwLock<Option<Arc<CertifiedKey>>>,
}

impl ResolvesServerCert for CertResolver {
    fn resolve(&self, hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        let peer = hello
            .alpn()
            .is_some_and(|mut protocols| protocols.any(|p| p == PEER_ALPN));
        let own = (!peer).then(|| read(&self.own).clone()).flatten();
        Some(own.unwrap_or_else(|| self.node.clone()))
    }
}

/// Generated once and kept in the state dir, so browsers see the same certificate after a
/// restart. A new peer secret makes a new one.
fn node_cert(dir: &Path, name: &str, ca: Option<&ClusterCa>) -> Result<Arc<CertifiedKey>> {
    let (cert_path, key_path) = (dir.join(CERT_FILE), dir.join(KEY_FILE));
    let verifier = ca.map(ClusterCa::verifier).transpose()?;
    if let Ok(stored) = load(&cert_path, &key_path) {
        let trusted = match (&verifier, stored.end_entity_cert()) {
            (None, _) => true,
            (Some(verifier), Ok(cert)) => verifier.accepts(cert),
            (Some(_), Err(_)) => false,
        };
        if trusted {
            return Ok(stored);
        }
    }
    let (cert, key) = match ca {
        Some(ca) => ca.issue(name)?,
        None => {
            let key = generate_key()?;
            (leaf_params(name)?.self_signed(&key)?, key)
        }
    };
    atomic_write(&key_path, key.serialize_pem().as_bytes())
        .with_context(|| format!("writing {}", key_path.display()))?;
    atomic_write(&cert_path, cert.pem().as_bytes())
        .with_context(|| format!("writing {}", cert_path.display()))?;
    info!("created a TLS certificate in {}", cert_path.display());
    load(&cert_path, &key_path)
}

pub fn generated_cert_path(state_dir: &Path) -> PathBuf {
    state_dir.join(CERT_FILE)
}

pub fn check_files(cert: &Path, key: &Path) -> Result<()> {
    load(cert, key).map(|_| ())
}

fn load(cert: &Path, key: &Path) -> Result<Arc<CertifiedKey>> {
    let chain = CertificateDer::pem_file_iter(cert)
        .and_then(Iterator::collect::<Result<Vec<_>, _>>)
        .with_context(|| format!("reading {}", cert.display()))?;
    ensure!(!chain.is_empty(), "{} holds no certificate", cert.display());
    let private =
        PrivateKeyDer::from_pem_file(key).with_context(|| format!("reading {}", key.display()))?;
    let certified = CertifiedKey::from_der(chain, private, &provider())
        .with_context(|| format!("{} does not belong to {}", key.display(), cert.display()))?;
    Ok(Arc::new(certified))
}

async fn reload_loop(resolver: Arc<CertResolver>, cert: PathBuf, key: PathBuf) -> Result<()> {
    let (cert, key) = (cert.as_path(), key.as_path());
    let mut seen = modified(cert, key);
    let mut tick = tokio::time::interval(RELOAD_INTERVAL);
    loop {
        tick.tick().await;
        let now = modified(cert, key);
        if now == seen {
            continue;
        }
        // Until both files fit together, e.g. halfway through a renewal, try again next time.
        match load(cert, key) {
            Ok(loaded) => {
                *write(&resolver.own) = Some(loaded);
                seen = now;
                info!("reloaded the TLS certificate from {}", cert.display());
            }
            Err(e) => warn!("keeping the current TLS certificate: {e:#}"),
        }
    }
}

fn modified(cert: &Path, key: &Path) -> [Option<SystemTime>; 2] {
    [cert, key].map(|path| std::fs::metadata(path).and_then(|m| m.modified()).ok())
}

#[cfg(test)]
mod tests {
    use tokio_rustls::rustls::ClientConfig;
    use tokio_rustls::rustls::crypto::CryptoProvider;
    use tokio_rustls::rustls::crypto::aws_lc_rs::kx_group::{X25519, X25519MLKEM768};
    use tokio_rustls::rustls::pki_types::ServerName;
    use tokio_rustls::{TlsAcceptor, TlsConnector};

    use super::*;
    use crate::ha::auth::PeerKey;

    fn cluster() -> ClusterCa {
        ClusterCa::derive(&PeerKey::derive("a-long-shared-secret").unwrap()).unwrap()
    }

    fn server(name: &str, ca: &ClusterCa) -> ServerTls {
        let dir = std::env::temp_dir().join(format!("gerty-tls-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let node = NodeConfig {
            name: "dhcp1".into(),
            state_dir: dir,
            ..NodeConfig::default()
        };
        ServerTls::new(&node, Some(ca)).unwrap()
    }

    async fn handshake(
        server: Arc<ServerConfig>,
        client: ClientConfig,
    ) -> std::io::Result<tokio_rustls::client::TlsStream<tokio::io::DuplexStream>> {
        let (a, b) = tokio::io::duplex(64 * 1024);
        let accept = tokio::spawn(TlsAcceptor::from(server).accept(b));
        let name = ServerName::try_from("gerty").unwrap();
        let stream = TlsConnector::from(Arc::new(client)).connect(name, a).await;
        let _ = accept.await;
        stream
    }

    #[tokio::test]
    async fn peers_talk_tls13_with_a_post_quantum_key_exchange() {
        let ca = cluster();
        let tls = server("pq", &ca);
        let stream = handshake(tls.config.clone(), ca.client_config().unwrap())
            .await
            .unwrap();
        let (_, conn) = stream.get_ref();
        assert_eq!(conn.protocol_version(), Some(TLS13.version));
        assert_eq!(
            conn.negotiated_key_exchange_group().map(|g| g.name()),
            Some(X25519MLKEM768.name())
        );
    }

    #[tokio::test]
    async fn peers_refuse_a_classic_key_exchange() {
        let ca = cluster();
        let tls = server("classic", &ca);
        let classic = CryptoProvider {
            kx_groups: vec![X25519],
            ..(*provider()).clone()
        };
        let config = ServerConfig::builder_with_provider(classic.into())
            .with_protocol_versions(&[&TLS13])
            .unwrap()
            .with_no_client_auth()
            .with_cert_resolver(tls.resolver.clone());
        assert!(
            handshake(Arc::new(config), ca.client_config().unwrap())
                .await
                .is_err()
        );
    }
}
