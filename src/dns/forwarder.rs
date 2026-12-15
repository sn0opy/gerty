use std::sync::{Arc, RwLock};

use hickory_proto::op::{Edns, Message};

use super::EDNS_PAYLOAD;
use super::cache::{CacheStatus, DnsCache};
use super::upstream::{Bootstrap, UpstreamStatus, Upstreams};
use super::zone::is_within;
use crate::config::{DnsConfig, UpstreamStrategy};
use crate::util::{read, write};

const MIB: usize = 1 << 20;

/// Answers names outside the local zones from the cache or the upstreams.
pub struct Forwarder {
    routes: RwLock<Arc<Routes>>,
    cache: DnsCache,
}

/// The default upstreams and those of forwarded domains, longest domain first.
struct Routes {
    default: Upstreams,
    forwards: Vec<(String, Upstreams)>,
}

impl Routes {
    fn new(config: &DnsConfig) -> Self {
        let bootstrap = Arc::new(Bootstrap::new(config.bootstrap.clone()));
        let mut forwards: Vec<_> = config
            .forwards
            .iter()
            .map(|f| {
                let upstreams = Upstreams::new(&f.upstreams, config.upstream_strategy, &bootstrap);
                (f.domain.clone(), upstreams)
            })
            .collect();
        forwards.sort_by_key(|(domain, _)| std::cmp::Reverse(domain.len()));
        Self {
            default: Upstreams::new(&config.upstreams, config.upstream_strategy, &bootstrap),
            forwards,
        }
    }

    fn for_query(&self, query: &Message) -> &Upstreams {
        let Some(name) = query.queries.first().map(|q| q.name.to_ascii()) else {
            return &self.default;
        };
        let name = name.strip_suffix('.').unwrap_or(&name);
        self.forwards
            .iter()
            .find(|(domain, _)| is_within(name, domain))
            .map_or(&self.default, |(_, upstreams)| upstreams)
    }

    fn set_strategy(&self, strategy: UpstreamStrategy) {
        self.default.set_strategy(strategy);
        for (_, upstreams) in &self.forwards {
            upstreams.set_strategy(strategy);
        }
    }

    fn status(&self) -> Vec<UpstreamStatus> {
        let mut status = self.default.status();
        for (domain, upstreams) in &self.forwards {
            status.extend(upstreams.status().into_iter().map(|s| UpstreamStatus {
                domain: Some(domain.clone()),
                ..s
            }));
        }
        status
    }
}

impl Forwarder {
    pub fn new(config: &DnsConfig) -> Self {
        Self {
            routes: RwLock::new(Arc::new(Routes::new(config))),
            cache: DnsCache::new(cache_bytes(config)),
        }
    }

    pub fn apply_config(&self, previous: &DnsConfig, next: &DnsConfig) {
        let servers_changed = previous.upstreams != next.upstreams
            || previous.forwards != next.forwards
            || previous.bootstrap != next.bootstrap;
        if servers_changed {
            *write(&self.routes) = Arc::new(Routes::new(next));
            self.cache.clear();
        } else if previous.upstream_strategy != next.upstream_strategy {
            read(&self.routes).set_strategy(next.upstream_strategy);
        }
        if previous.cache_size_mib != next.cache_size_mib {
            self.cache.resize(cache_bytes(next));
        }
    }

    /// The answer carries the request's ID; the flag tells whether it came from the cache.
    pub async fn resolve(&self, req: &Message) -> Option<(Message, bool)> {
        if let Some(mut hit) = self.cache.get(req) {
            hit.metadata.id = req.metadata.id;
            return Some((hit, true));
        }
        let routes = read(&self.routes).clone();
        let query = upstream_query(req)?;
        let (mut resp, wire_len) = routes.for_query(&query).resolve(&query).await?;
        self.cache.insert(req, &resp, wire_len);
        resp.metadata.id = req.metadata.id;
        Some((resp, false))
    }

    pub fn upstream_status(&self) -> Vec<UpstreamStatus> {
        read(&self.routes).status()
    }

    pub fn cache_status(&self) -> CacheStatus {
        self.cache.status()
    }
}

/// A clean query with a random ID; client EDNS options such as subnet hints are not passed on.
fn upstream_query(req: &Message) -> Option<Message> {
    let mut query = Message::query();
    query.metadata.id = rand::random();
    query.metadata.recursion_desired = true;
    query.metadata.checking_disabled = req.metadata.checking_disabled;
    query.add_query(req.queries.first()?.clone());
    let mut edns = Edns::new();
    edns.set_max_payload(EDNS_PAYLOAD);
    edns.set_dnssec_ok(req.edns.as_ref().is_some_and(|e| e.flags().dnssec_ok));
    query.edns = Some(edns);
    Some(query)
}

fn cache_bytes(config: &DnsConfig) -> usize {
    config.cache_size_mib as usize * MIB
}
