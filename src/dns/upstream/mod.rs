mod bootstrap;
mod health;
mod https;
mod strategy;
mod stream;
mod tls;
mod udp;
mod wire;

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use futures_util::StreamExt;
use futures_util::stream::FuturesUnordered;
use hickory_proto::op::{Message, ResponseCode};
use schemars::JsonSchema;
use serde::Serialize;
use tracing::warn;

pub use self::bootstrap::Bootstrap;
use self::bootstrap::ReqwestResolver;
use self::health::Health;
use self::https::Https;
use self::strategy::Picker;
use self::stream::{Dialer, Pipeline};
use self::tls::TlsDialer;
use self::wire::{check_response, is_final, is_truncated};
use crate::config::{Upstream, UpstreamStrategy};
use crate::util::http::USER_AGENT;
use crate::util::lock;

pub const ATTEMPT_TIMEOUT: Duration = Duration::from_secs(2);

pub struct Upstreams {
    servers: Vec<Arc<Server>>,
    picker: Picker,
}

struct Server {
    upstream: Upstream,
    transport: Transport,
    health: Mutex<Health>,
}

enum Transport {
    Udp { addr: SocketAddr, tcp: Pipeline },
    Stream(Pipeline),
    Https(Https),
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct UpstreamStatus {
    pub address: String,
    /// Set for upstreams that only serve one domain.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(with = "String")]
    pub domain: Option<String>,
    pub avg_ms: Option<f64>,
    pub answered: u64,
    pub failed: u64,
    pub healthy: bool,
    pub preferred: bool,
}

type Answer = Option<(Message, usize)>;

impl Upstreams {
    pub fn new(
        upstreams: &[Upstream],
        strategy: UpstreamStrategy,
        bootstrap: &Arc<Bootstrap>,
    ) -> Self {
        let mut https_client = None;
        let servers = upstreams
            .iter()
            .filter_map(|upstream| {
                let transport = match upstream {
                    Upstream::Udp(addr) => Transport::Udp {
                        addr: *addr,
                        tcp: Pipeline::new(Dialer::Tcp(*addr)),
                    },
                    Upstream::Tcp(addr) => Transport::Stream(Pipeline::new(Dialer::Tcp(*addr))),
                    Upstream::Tls { host, port } => {
                        Transport::Stream(Pipeline::new(Dialer::Tls(TlsDialer {
                            host: host.clone(),
                            port: *port,
                            bootstrap: bootstrap.clone(),
                        })))
                    }
                    Upstream::Https(url) => {
                        let client = match &https_client {
                            Some(client) => client,
                            None => https_client.insert(https_client_for(bootstrap)?),
                        };
                        Transport::Https(Https {
                            client: client.clone(),
                            url: url.parse().ok()?,
                        })
                    }
                };
                Some(Arc::new(Server {
                    upstream: upstream.clone(),
                    transport,
                    health: Mutex::new(Health::default()),
                }))
            })
            .collect();
        Self {
            servers,
            picker: Picker::new(strategy),
        }
    }

    pub fn set_strategy(&self, strategy: UpstreamStrategy) {
        self.picker.set(strategy);
    }

    /// Returns the first usable answer and its size on the wire.
    pub async fn resolve(&self, query: &Message) -> Answer {
        let bytes: Arc<[u8]> = query.to_vec().ok()?.into();
        let query = Arc::new(query.clone());
        let (order, healthy) = self.picker.order(self.health().iter());
        let mut fallback = None;
        let rest = if self.picker.strategy() == UpstreamStrategy::Parallel && healthy > 1 {
            let mut asked: FuturesUnordered<_> = order[..healthy]
                .iter()
                .map(|&i| ask(self.servers[i].clone(), bytes.clone(), query.clone()))
                .collect();
            while let Some(answer) = asked.next().await {
                match answer {
                    Some(resp) if is_final(&resp.0) => {
                        // The others still finish, so their health and latency stay known.
                        tokio::spawn(async move { while asked.next().await.is_some() {} });
                        return Some(resp);
                    }
                    Some(resp) => fallback = Some(resp),
                    None => {}
                }
            }
            &order[healthy..]
        } else {
            &order[..]
        };
        for &i in rest {
            match ask(self.servers[i].clone(), bytes.clone(), query.clone()).await {
                Some(resp) if is_final(&resp.0) => return Some(resp),
                Some(resp) => fallback = Some(resp),
                None => {}
            }
        }
        fallback
    }

    fn health(&self) -> Vec<Health> {
        self.servers.iter().map(|s| *lock(&s.health)).collect()
    }

    pub fn status(&self) -> Vec<UpstreamStatus> {
        let health = self.health();
        let preferred = self.picker.preferred(health.iter());
        let now = Instant::now();
        self.servers
            .iter()
            .zip(&health)
            .enumerate()
            .map(|(i, (server, health))| UpstreamStatus {
                address: server.upstream.to_string(),
                domain: None,
                avg_ms: health.rtt_ms,
                answered: health.answered,
                failed: health.failed,
                healthy: !health.backing_off(now),
                preferred: preferred == Some(i) && health.answered > 0,
            })
            .collect()
    }
}

/// One attempt at one upstream, recorded in its health. A refusal counts as a failure,
/// since that upstream will not serve us; SERVFAIL is often about the name, so it counts
/// as neither.
async fn ask(server: Arc<Server>, bytes: Arc<[u8]>, query: Arc<Message>) -> Answer {
    let started = Instant::now();
    let answer = tokio::time::timeout(ATTEMPT_TIMEOUT, server.exchange(&bytes))
        .await
        .unwrap_or_else(|_| Err(anyhow!("timed out")))
        .and_then(|bytes| Ok((check_response(&bytes, &query)?, bytes.len())));
    let mut health = lock(&server.health);
    let upstream = &server.upstream;
    match &answer {
        Ok((resp, _)) => match resp.metadata.response_code {
            ResponseCode::Refused => health.failed(upstream, "refused the query"),
            ResponseCode::ServFail => {}
            _ => health.answered(started.elapsed()),
        },
        Err(e) => health.failed(upstream, &format!("{e:#}")),
    }
    answer.ok()
}

impl Server {
    async fn exchange(&self, query: &[u8]) -> Result<Vec<u8>> {
        match &self.transport {
            Transport::Udp { addr, tcp } => {
                let resp = udp::exchange(*addr, query).await?;
                if is_truncated(&resp) {
                    return tcp.exchange(query).await;
                }
                Ok(resp)
            }
            Transport::Stream(pipeline) => pipeline.exchange(query).await,
            Transport::Https(https) => https.exchange(query).await,
        }
    }
}

fn https_client_for(bootstrap: &Arc<Bootstrap>) -> Option<reqwest::Client> {
    reqwest::Client::builder()
        .dns_resolver(Arc::new(ReqwestResolver(bootstrap.clone())))
        .user_agent(USER_AGENT)
        // A redirect could lead to plain HTTP, and resolvers have no reason to send one.
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .inspect_err(|e| warn!("DNS-over-HTTPS unavailable: {e}"))
        .ok()
}
