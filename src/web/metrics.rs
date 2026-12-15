use std::sync::Arc;
use std::sync::atomic::Ordering;

use axum::extract::State;
use axum::http::header;
use axum::response::IntoResponse;

use crate::config::Config;
use crate::dns::UpstreamStatus;
use crate::state::AppState;
use crate::util::now_secs;
use crate::util::prometheus::{CONTENT_TYPE, Exposition};

/// Everything is per node; scrape each of them.
pub async fn metrics(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    let config = state.config();
    let mut m = Exposition::default();
    node(&mut m, &state, &config);
    dhcp(&mut m, &state, &config);
    dns(&mut m, &state, &config);
    ntp(&mut m, &state);
    ([(header::CONTENT_TYPE, CONTENT_TYPE)], m.finish())
}

fn flag(on: bool) -> f64 {
    if on { 1.0 } else { 0.0 }
}

fn node(m: &mut Exposition, state: &AppState, config: &Config) {
    let role = format!("{:?}", config.node.role).to_lowercase();
    m.gauge("gerty_info", "Node name, role and version.")
        .sample(
            &[
                ("node", &config.node.name),
                ("role", &role),
                ("version", env!("CARGO_PKG_VERSION")),
            ],
            1.0,
        );
    m.gauge("gerty_config_revision", "Revision of the shared config.")
        .value(config.shared.meta.revision as f64);
    let peers = state.ha.views();
    let mut up = m.gauge("gerty_peer_up", "Whether the peer answers.");
    for peer in &peers {
        let name = peer.name.as_deref().unwrap_or_default();
        up.sample(&[("peer", &peer.url), ("name", name)], flag(peer.reachable));
    }
    let mut synced = m.gauge(
        "gerty_peer_in_sync",
        "Whether leases are pushed to the peer.",
    );
    for peer in &peers {
        synced.sample(&[("peer", &peer.url)], flag(peer.in_sync));
    }
    m.gauge("gerty_devices", "Devices that ever held a lease.")
        .value(state.inventory.len() as f64);
    m.gauge(
        "gerty_vendor_prefixes",
        "Entries in the device vendor list.",
    )
    .value(state.inventory.vendors.status().prefixes as f64);
    let notifier = &state.notifier;
    m.counter("gerty_notifications_sent_total", "Notifications delivered.")
        .value(notifier.sent.load(Ordering::Relaxed) as f64);
    m.counter(
        "gerty_notifications_failed_total",
        "Notifications a service refused or missed.",
    )
    .value(notifier.failed.load(Ordering::Relaxed) as f64);
}

fn dhcp(m: &mut Exposition, state: &AppState, config: &Config) {
    m.gauge(
        "gerty_dhcp_serving",
        "Whether this node answers DHCP requests.",
    )
    .value(flag(state.ha.serving()));
    let subnets = &config.shared.dhcp.subnets;
    let now = now_secs();
    let mut active = vec![0u32; subnets.len()];
    for lease in state.leases.read().iter().filter(|l| l.is_active(now)) {
        if let Some(i) = subnets.iter().position(|s| s.cidr.contains(&lease.ip)) {
            active[i] += 1;
        }
    }
    let names: Vec<String> = subnets.iter().map(|s| s.cidr.to_string()).collect();
    let mut leases = m.gauge("gerty_dhcp_leases", "Active leases per subnet.");
    for (name, count) in names.iter().zip(&active) {
        leases.sample(&[("subnet", name)], f64::from(*count));
    }
    let mut pool = m.gauge(
        "gerty_dhcp_pool_addresses",
        "Addresses in the pool per subnet.",
    );
    for (name, subnet) in names.iter().zip(subnets) {
        pool.sample(&[("subnet", name)], f64::from(subnet.pool_size()));
    }
    let mut messages = m.counter(
        "gerty_dhcp_messages_total",
        "DHCP messages received and sent.",
    );
    for (kind, count) in state.dhcp.messages.get() {
        let kind = format!("{kind:?}").to_lowercase();
        messages.sample(&[("type", &kind)], count as f64);
    }
}

fn dns(m: &mut Exposition, state: &AppState, config: &Config) {
    let mut queries = m.counter(
        "gerty_dns_queries_total",
        "DNS queries by how they were answered.",
    );
    for (outcome, count) in state.dns_stats.totals() {
        queries.sample(&[("outcome", outcome.name())], count as f64);
    }
    let blocking = config.shared.filtering.is_blocking(now_secs());
    m.gauge("gerty_dns_blocking", "Whether filtering blocks right now.")
        .value(flag(blocking));
    let mut rules = m.gauge("gerty_dns_filter_rules", "Block rules per list.");
    for list in state.filter.list_status() {
        rules.sample(&[("list", &list.url)], list.rules as f64);
    }

    let cache = state.forwarder.cache_status();
    m.gauge("gerty_dns_cache_entries", "Cached answers.")
        .value(cache.entries as f64);
    m.gauge("gerty_dns_cache_bytes", "Memory used by cached answers.")
        .value(cache.used_bytes as f64);
    m.counter(
        "gerty_dns_cache_hits_total",
        "Queries answered from the cache.",
    )
    .value(cache.hits as f64);
    m.counter(
        "gerty_dns_cache_misses_total",
        "Queries not found in the cache.",
    )
    .value(cache.misses as f64);

    let upstreams = state.forwarder.upstream_status();
    let mut answers = m.counter(
        "gerty_dns_upstream_answers_total",
        "Answers per upstream since the upstreams last changed.",
    );
    for u in &upstreams {
        answers.sample(&upstream_labels(u), u.answered as f64);
    }
    let mut failures = m.counter(
        "gerty_dns_upstream_failures_total",
        "Failed queries per upstream since the upstreams last changed.",
    );
    for u in &upstreams {
        failures.sample(&upstream_labels(u), u.failed as f64);
    }
    let mut healthy = m.gauge(
        "gerty_dns_upstream_healthy",
        "Whether the upstream is not backing off.",
    );
    for u in &upstreams {
        healthy.sample(&upstream_labels(u), flag(u.healthy));
    }
    let mut rtt = m.gauge(
        "gerty_dns_upstream_rtt_seconds",
        "Average response time per upstream.",
    );
    for u in &upstreams {
        if let Some(ms) = u.avg_ms {
            rtt.sample(&upstream_labels(u), ms / 1000.0);
        }
    }
}

/// Forwarded domains have upstreams of their own.
fn upstream_labels(upstream: &UpstreamStatus) -> [(&'static str, &str); 2] {
    [
        ("upstream", &upstream.address),
        ("domain", upstream.domain.as_deref().unwrap_or_default()),
    ]
}

fn ntp(m: &mut Exposition, state: &AppState) {
    let sync = state.clock.current();
    m.gauge("gerty_ntp_synced", "Whether the time is synchronized.")
        .value(flag(sync.is_some()));
    if let Some(sync) = sync {
        m.gauge(
            "gerty_ntp_offset_seconds",
            "Offset of the system clock from the selected time.",
        )
        .value(sync.offset_ms / 1000.0);
        m.gauge("gerty_ntp_stratum", "Stratum served to clients.")
            .value(f64::from(sync.served_stratum()));
    }
    let mut offsets = m.gauge(
        "gerty_ntp_source_offset_seconds",
        "Offset measured against each source.",
    );
    for source in state.ntp_sources.get() {
        if let Some(ms) = source.offset_ms {
            offsets.sample(&[("source", &source.name)], ms / 1000.0);
        }
    }
}
