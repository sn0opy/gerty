use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;

use axum::Json;
use axum::extract::{Query, State};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::config::Config;
use crate::dns::filter::pattern::normalize;
use crate::dns::filter::rewrites::Target;
use crate::dns::filter::{SourceInfo, Verdict};
use crate::dns::stats::{Counts, HourCounts};
use crate::dns::{CacheStatus, UpstreamStatus, lookup_ptr};
use crate::state::AppState;
use crate::util::now_secs;
use crate::web::error::{ApiError, ApiResult};

const TOP_ENTRIES: usize = 10;

#[derive(Serialize, JsonSchema)]
pub struct Stats {
    counts: Counts,
    avg_upstream_ms: Option<f64>,
    hours: Vec<HourCounts>,
    top_domains: Vec<Ranked>,
    top_blocked: Vec<Ranked>,
    top_clients: Vec<RankedClient>,
    upstreams: Vec<UpstreamStatus>,
    cache: CacheStatus,
}

#[derive(Serialize, JsonSchema)]
struct Ranked {
    name: String,
    count: u64,
}

#[derive(Serialize, JsonSchema)]
struct RankedClient {
    ip: IpAddr,
    name: Option<String>,
    count: u64,
}

pub async fn stats(State(state): State<Arc<AppState>>) -> Json<Stats> {
    let summary = state.dns_stats.summary(TOP_ENTRIES);
    let config = state.config();
    let ranked = |entries: Vec<(String, u64)>| {
        entries
            .into_iter()
            .map(|(name, count)| Ranked { name, count })
            .collect()
    };
    Json(Stats {
        avg_upstream_ms: summary.counts.avg_upstream_ms(),
        counts: summary.counts,
        hours: summary.hours,
        top_domains: ranked(summary.top_domains),
        top_blocked: ranked(summary.top_blocked),
        top_clients: summary
            .top_clients
            .into_iter()
            .map(|(ip, count)| RankedClient {
                ip,
                name: client_name(&state, &config, ip),
                count,
            })
            .collect(),
        upstreams: state.forwarder.upstream_status(),
        cache: state.forwarder.cache_status(),
    })
}

fn client_name(state: &AppState, config: &Config, ip: IpAddr) -> Option<String> {
    match ip {
        IpAddr::V4(Ipv4Addr::LOCALHOST) => Some("localhost".into()),
        IpAddr::V4(v4) => lookup_ptr(config, &state.leases.read(), v4),
        IpAddr::V6(_) => None,
    }
}

#[derive(Deserialize, JsonSchema)]
pub struct CheckQuery {
    name: String,
}

#[derive(Serialize, JsonSchema)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum Check {
    Rewritten { answers: Vec<String> },
    Blocked { source: SourceInfo, active: bool },
    Allowed { source: SourceInfo },
    Unlisted,
}

/// Explains what the resolver would do with a name, ignoring the local DHCP zone.
pub async fn check(
    State(state): State<Arc<AppState>>,
    Query(query): Query<CheckQuery>,
) -> ApiResult<Json<Check>> {
    let name =
        normalize(&query.name).ok_or_else(|| ApiError::bad_request("not a valid domain name"))?;
    if let Some(targets) = state.filter.user_rules().rewrites.find(&name) {
        let answers = targets.iter().map(describe_target).collect();
        return Ok(Json(Check::Rewritten { answers }));
    }
    let active = state.config().shared.filtering.is_blocking(now_secs());
    Ok(Json(match state.filter.check(&name) {
        Verdict::Blocked(source) => Check::Blocked {
            source: state.filter.describe(source),
            active,
        },
        Verdict::Allowed(source) => Check::Allowed {
            source: state.filter.describe(source),
        },
        Verdict::Unlisted => Check::Unlisted,
    }))
}

fn describe_target(target: &Target) -> String {
    match target {
        Target::V4(ip) => ip.to_string(),
        Target::V6(ip) => ip.to_string(),
        Target::Cname(name) => format!("CNAME {}", name.to_ascii().trim_end_matches('.')),
    }
}
