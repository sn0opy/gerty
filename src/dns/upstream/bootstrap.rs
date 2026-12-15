use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use hickory_proto::op::{Message, Query};
use hickory_proto::rr::{Name, RData, RecordType};

use super::wire::check_response;
use super::{ATTEMPT_TIMEOUT, udp};
use crate::config::{DNS_PORT, Host};
use crate::util::lock;

const MIN_TTL: u32 = 60;
const MAX_TTL: u32 = 3600;

/// Looks up upstream hostnames through plain DNS servers, never through ourselves.
pub struct Bootstrap {
    servers: Vec<IpAddr>,
    cache: Mutex<HashMap<String, (Vec<IpAddr>, Instant)>>,
}

impl Bootstrap {
    pub fn new(servers: Vec<IpAddr>) -> Self {
        Self {
            servers,
            cache: Mutex::new(HashMap::new()),
        }
    }

    pub async fn resolve(&self, host: &Host) -> Result<Vec<IpAddr>> {
        match host {
            Host::Ip(ip) => Ok(vec![*ip]),
            Host::Name(name) => self.resolve_name(name).await,
        }
    }

    pub async fn resolve_name(&self, name: &str) -> Result<Vec<IpAddr>> {
        if let Some((ips, expires)) = lock(&self.cache).get(name)
            && *expires > Instant::now()
        {
            return Ok(ips.clone());
        }
        for qtype in [RecordType::A, RecordType::AAAA] {
            if let Some((ips, ttl)) = self.lookup(name, qtype).await {
                let expires =
                    Instant::now() + Duration::from_secs(ttl.clamp(MIN_TTL, MAX_TTL).into());
                lock(&self.cache).insert(name.to_string(), (ips.clone(), expires));
                return Ok(ips);
            }
        }
        Err(anyhow!("bootstrap servers could not resolve {name}"))
    }

    async fn lookup(&self, name: &str, qtype: RecordType) -> Option<(Vec<IpAddr>, u32)> {
        let mut query = Message::query();
        query.metadata.id = rand::random();
        query.metadata.recursion_desired = true;
        let mut qname = Name::from_ascii(name).ok()?;
        qname.set_fqdn(true);
        query.add_query(Query::query(qname, qtype));
        let bytes = query.to_vec().ok()?;
        for server in &self.servers {
            let exchange = udp::exchange(SocketAddr::new(*server, DNS_PORT), &bytes);
            let Ok(Ok(resp)) = tokio::time::timeout(ATTEMPT_TIMEOUT, exchange).await else {
                continue;
            };
            let Ok(resp) = check_response(&resp, &query) else {
                continue;
            };
            let ips: Vec<IpAddr> = resp
                .answers
                .iter()
                .filter_map(|r| match &r.data {
                    RData::A(a) => Some(IpAddr::V4(a.0)),
                    RData::AAAA(aaaa) => Some(IpAddr::V6(aaaa.0)),
                    _ => None,
                })
                .collect();
            if !ips.is_empty() {
                let ttl = resp.answers.iter().map(|r| r.ttl).min().unwrap_or(MIN_TTL);
                return Some((ips, ttl));
            }
        }
        None
    }
}

/// Lets reqwest resolve DoH hostnames through the bootstrap servers.
pub struct ReqwestResolver(pub Arc<Bootstrap>);

impl reqwest::dns::Resolve for ReqwestResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let bootstrap = self.0.clone();
        let name = name.as_str().to_string();
        Box::pin(async move {
            let ips = bootstrap.resolve_name(&name).await?;
            let addrs: reqwest::dns::Addrs =
                Box::new(ips.into_iter().map(|ip| SocketAddr::new(ip, 0)));
            Ok(addrs)
        })
    }
}
