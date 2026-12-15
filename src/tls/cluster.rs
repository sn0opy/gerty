//! Nodes trust each other through a CA whose key each of them derives from the peer secret,
//! so a node that knows the secret needs nothing else to talk to the others over TLS.

use std::sync::Arc;

use anyhow::{Result, anyhow};
use rcgen::{
    BasicConstraints, Certificate, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa,
    Issuer, KeyPair, KeyUsagePurpose, PKCS_ECDSA_P384_SHA384,
};
use tokio_rustls::rustls::client::danger::{
    HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier,
};
use tokio_rustls::rustls::client::verify_server_cert_signed_by_trust_anchor;
use tokio_rustls::rustls::crypto::aws_lc_rs::kx_group::X25519MLKEM768;
use tokio_rustls::rustls::crypto::{
    CryptoProvider, WebPkiSupportedAlgorithms, verify_tls12_signature, verify_tls13_signature,
};
use tokio_rustls::rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use tokio_rustls::rustls::server::ParsedCertificate;
use tokio_rustls::rustls::version::TLS13;
use tokio_rustls::rustls::{
    ClientConfig, DigitallySignedStruct, Error, RootCertStore, SignatureScheme,
};

use super::{PEER_ALPN, provider};
use crate::ha::auth::PeerKey;
use crate::util::is_valid_hostname;

const CA_NAME: &str = "gerty cluster";

/// PKCS#8 framing of a P-384 private key without its public half, which is computed on import.
const P384_PKCS8_PREFIX: [u8; 32] = [
    0x30, 0x4e, 0x02, 0x01, 0x00, 0x30, 0x10, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01,
    0x06, 0x05, 0x2b, 0x81, 0x04, 0x00, 0x22, 0x04, 0x37, 0x30, 0x35, 0x02, 0x01, 0x01, 0x04, 0x30,
];
const P384_SCALAR_LEN: usize = 48;

pub struct ClusterCa {
    issuer: Issuer<'static, KeyPair>,
    cert: CertificateDer<'static>,
}

impl ClusterCa {
    pub fn derive(key: &PeerKey) -> Result<Self> {
        // A derived scalar is out of range with a negligible chance; the next attempt fixes that.
        let key_pair = (0u8..4)
            .find_map(|attempt| {
                let scalar = derive_scalar(key, attempt);
                KeyPair::try_from([P384_PKCS8_PREFIX.as_slice(), &scalar].concat()).ok()
            })
            .ok_or_else(|| anyhow!("deriving the cluster key failed"))?;
        let mut params = CertificateParams::default();
        params.distinguished_name.push(DnType::CommonName, CA_NAME);
        params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
        params.key_usages = vec![KeyUsagePurpose::KeyCertSign];
        let cert = params.self_signed(&key_pair)?.der().clone();
        Ok(Self {
            issuer: Issuer::new(params, key_pair),
            cert,
        })
    }

    /// A certificate for this node, valid for peers whatever name or address they use.
    pub fn issue(&self, node: &str) -> Result<(Certificate, KeyPair)> {
        let key = generate_key()?;
        let cert = leaf_params(node)?.signed_by(&key, &self.issuer)?;
        Ok((cert, key))
    }

    pub fn verifier(&self) -> Result<Arc<ClusterVerifier>> {
        let mut roots = RootCertStore::empty();
        roots.add(self.cert.clone())?;
        Ok(Arc::new(ClusterVerifier {
            roots,
            algorithms: provider().signature_verification_algorithms,
        }))
    }

    /// TLS settings for talking to peers, who must present a certificate from this CA and
    /// agree on a post-quantum key exchange.
    pub fn client_config(&self) -> Result<ClientConfig> {
        let provider = CryptoProvider {
            kx_groups: vec![X25519MLKEM768],
            ..(*provider()).clone()
        };
        let mut config = ClientConfig::builder_with_provider(provider.into())
            .with_protocol_versions(&[&TLS13])?
            .dangerous()
            .with_custom_certificate_verifier(self.verifier()?)
            .with_no_client_auth();
        config.alpn_protocols = vec![PEER_ALPN.to_vec(), b"http/1.1".to_vec()];
        Ok(config)
    }
}

/// The one key type for all certificates.
pub fn generate_key() -> Result<KeyPair> {
    Ok(KeyPair::generate_for(&PKCS_ECDSA_P384_SHA384)?)
}

fn derive_scalar(key: &PeerKey, attempt: u8) -> Vec<u8> {
    let label = b"gerty cluster ca v2";
    let mut scalar = [0u8, 1]
        .map(|half| key.subkey(&[label.as_slice(), &[attempt, half]].concat()))
        .concat();
    scalar.truncate(P384_SCALAR_LEN);
    scalar
}

pub fn leaf_params(node: &str) -> Result<CertificateParams> {
    let name = if is_valid_hostname(node) {
        node
    } else {
        "gerty"
    };
    let mut params = CertificateParams::new(vec![name.to_string()])?;
    params.distinguished_name.push(DnType::CommonName, name);
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    Ok(params)
}

/// Accepts certificates issued by the cluster CA for any name: peers are found by address,
/// and only nodes with the peer secret can have such a certificate.
#[derive(Debug)]
pub struct ClusterVerifier {
    roots: RootCertStore,
    algorithms: WebPkiSupportedAlgorithms,
}

impl ClusterVerifier {
    pub fn accepts(&self, cert: &CertificateDer<'_>) -> bool {
        self.check_chain(cert, &[], UnixTime::now()).is_ok()
    }

    fn check_chain(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        now: UnixTime,
    ) -> Result<(), Error> {
        let cert = ParsedCertificate::try_from(end_entity)?;
        verify_server_cert_signed_by_trust_anchor(
            &cert,
            &self.roots,
            intermediates,
            now,
            self.algorithms.all,
        )
    }
}

impl ServerCertVerifier for ClusterVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        self.check_chain(end_entity, intermediates, now)?;
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls12_signature(message, cert, dss, &self.algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls13_signature(message, cert, dss, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_secret_decides_which_certificates_peers_accept() {
        let key = PeerKey::derive("a-long-shared-secret").unwrap();
        let ours = ClusterCa::derive(&key).unwrap();
        let again = ClusterCa::derive(&key).unwrap();
        let theirs = ClusterCa::derive(&PeerKey::derive("another-secret-value").unwrap()).unwrap();

        let (cert, _) = again.issue("dhcp2").unwrap();
        assert!(ours.verifier().unwrap().accepts(cert.der()));
        assert!(!theirs.verifier().unwrap().accepts(cert.der()));

        let (odd_name, _) = ours.issue("not a host name").unwrap();
        assert!(ours.verifier().unwrap().accepts(odd_name.der()));

        let self_signed = leaf_params("dhcp2")
            .unwrap()
            .self_signed(&KeyPair::generate().unwrap())
            .unwrap();
        assert!(!ours.verifier().unwrap().accepts(self_signed.der()));
    }
}
