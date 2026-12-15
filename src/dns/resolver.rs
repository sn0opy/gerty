use std::net::IpAddr;
use std::time::Instant;

use hickory_proto::op::{Edns, Message, MessageType, OpCode, ResponseCode};

use super::access::{is_trusted, may_recurse};
use super::filter::pattern::{is_valid_name, lookup_key};
use super::stats::Outcome;
use super::{EDNS_PAYLOAD, Transport, answers, response, zone};
use crate::config::Config;
use crate::state::AppState;
use crate::util::now_secs;

const CLASSIC_UDP_PAYLOAD: u16 = 512;

pub async fn resolve(
    state: &AppState,
    query: &[u8],
    client: IpAddr,
    transport: Transport,
) -> Option<Vec<u8>> {
    let started = Instant::now();
    let req = Message::from_vec(query).ok()?;
    // Answering answers would let a spoofed packet bounce between two servers forever.
    if req.metadata.message_type == MessageType::Response {
        return None;
    }
    if req.metadata.op_code != OpCode::Query || req.queries.len() != 1 {
        return encode(response::error(&req, ResponseCode::NotImp), &req, transport);
    }
    let config = state.config();
    let (resp, name, outcome) = if is_trusted(&config, client) {
        let name = lookup_key(&req.queries[0].name.to_ascii());
        let (resp, outcome) = answer(state, &config, &req, &name, client).await;
        // The stats' memory bound assumes plausible names; escaped odd ones can be 4x longer.
        let logged = if is_valid_name(&name) {
            name
        } else {
            ".".into()
        };
        (resp, Some(logged), outcome)
    } else {
        (
            response::error(&req, ResponseCode::Refused),
            None,
            Outcome::Refused,
        )
    };
    state
        .dns_stats
        .record(client, name.as_deref(), outcome, started.elapsed());
    encode(resp, &req, transport)
}

/// Rewrites, then the local zone, then filtering, then the upstreams. Only trusted clients
/// get here.
async fn answer(
    state: &AppState,
    config: &Config,
    req: &Message,
    name: &str,
    client: IpAddr,
) -> (Message, Outcome) {
    let rules = state.filter.user_rules();
    if rules.rewrites.find(name).is_some() {
        let resp = answers::rewritten(state, config, &rules, req).await;
        return (resp, Outcome::Rewritten);
    }

    if zone::is_local(config, name)
        && let Some(mut resp) = zone::answer(config, &state.leases.read(), req)
    {
        resp.metadata.recursion_available = may_recurse(config, client);
        return (resp, Outcome::Local);
    }

    if !may_recurse(config, client) {
        return (
            response::error(req, ResponseCode::Refused),
            Outcome::Refused,
        );
    }

    let filtering = &config.shared.filtering;
    if filtering.is_blocking(now_secs()) && state.filter.check(name).is_blocked() {
        return (answers::blocked(req, filtering), Outcome::Blocked);
    }

    match state.forwarder.resolve(req).await {
        Some((resp, cached)) => {
            let outcome = if cached {
                Outcome::Cached
            } else {
                Outcome::Forwarded
            };
            (resp, outcome)
        }
        None => (
            response::error(req, ResponseCode::ServFail),
            Outcome::Failed,
        ),
    }
}

/// Answers repeat the question as asked: cached and upstream answers carry someone else's
/// letter case, which clients that randomize it reject. EDNS only goes to clients that use it.
fn encode(mut resp: Message, req: &Message, transport: Transport) -> Option<Vec<u8>> {
    resp.queries.clone_from(&req.queries);
    let udp_limit = match &req.edns {
        Some(client_edns) => {
            let mut edns = Edns::new();
            edns.set_max_payload(EDNS_PAYLOAD);
            edns.set_dnssec_ok(client_edns.flags().dnssec_ok);
            resp.edns = Some(edns);
            client_edns
                .max_payload()
                .clamp(CLASSIC_UDP_PAYLOAD, EDNS_PAYLOAD)
        }
        None => {
            resp.edns = None;
            CLASSIC_UDP_PAYLOAD
        }
    };
    let bytes = resp.to_vec().ok()?;
    if transport == Transport::Udp && bytes.len() > usize::from(udp_limit) {
        resp.answers.clear();
        resp.authorities.clear();
        resp.additionals.clear();
        resp.metadata.truncation = true;
        return resp.to_vec().ok();
    }
    Some(bytes)
}
