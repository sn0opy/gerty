use std::net::{Ipv4Addr, Ipv6Addr};

use hickory_proto::op::{Message, Query, ResponseCode};
use hickory_proto::rr::rdata::{A, AAAA, CNAME, SOA};
use hickory_proto::rr::{Name, RData, Record, RecordType};

use super::filter::UserRules;
use super::filter::pattern::lookup_key;
use super::filter::rewrites::Target;
use super::{response, zone};
use crate::config::{BlockingMode, Config, FilteringConfig};
use crate::state::AppState;

const MAX_CNAME_CHAIN: usize = 8;
const BLOCKED_SOA_REFRESH: i32 = 1800;
const BLOCKED_SOA_RETRY: i32 = 900;
const BLOCKED_SOA_EXPIRE: i32 = 604_800;

/// Answers without addresses carry an SOA so clients cache them for `blocked_ttl` too (RFC 2308).
pub fn blocked(req: &Message, filtering: &FilteringConfig) -> Message {
    let mut resp = response::recursive(req);
    let Some(query) = req.queries.first() else {
        return resp;
    };
    let ttl = filtering.blocked_ttl;
    let address = match (filtering.blocking_mode, query.query_type) {
        (BlockingMode::NullIp, RecordType::A) => Some(RData::A(A(Ipv4Addr::UNSPECIFIED))),
        (BlockingMode::NullIp, RecordType::AAAA) => Some(RData::AAAA(AAAA(Ipv6Addr::UNSPECIFIED))),
        _ => None,
    };
    match address {
        Some(rdata) => resp
            .answers
            .push(Record::from_rdata(query.name.clone(), ttl, rdata)),
        None => {
            if filtering.blocking_mode == BlockingMode::NxDomain {
                resp.metadata.response_code = ResponseCode::NXDomain;
            }
            resp.authorities.push(blocked_soa(&query.name, ttl));
        }
    }
    resp
}

fn blocked_soa(name: &Name, ttl: u32) -> Record {
    let server = Name::from_ascii("blocked.invalid.").unwrap_or_else(|_| Name::root());
    let soa = SOA::new(
        server.clone(),
        server,
        1,
        BLOCKED_SOA_REFRESH,
        BLOCKED_SOA_RETRY,
        BLOCKED_SOA_EXPIRE,
        ttl,
    );
    Record::from_rdata(name.clone(), ttl, RData::SOA(soa))
}

/// Follows rewrites (and CNAMEs pointing at other rewrites) and resolves the final target
/// through the local zone or the upstreams.
pub async fn rewritten(
    state: &AppState,
    config: &Config,
    rules: &UserRules,
    req: &Message,
) -> Message {
    let mut resp = response::recursive(req);
    let Some(query) = req.queries.first() else {
        return resp;
    };
    let qtype = query.query_type;
    let ttl = config.shared.dns.ttl;
    let mut current = query.name.clone();

    for _ in 0..MAX_CNAME_CHAIN {
        let Some(targets) = rules.rewrites.find(&lookup_key(&current.to_ascii())) else {
            resp.answers
                .extend(resolve_elsewhere(state, config, &current, qtype).await);
            break;
        };
        let cname = targets.iter().find_map(|t| match t {
            Target::Cname(name) => Some(name.clone()),
            _ => None,
        });
        match cname {
            Some(next) => {
                resp.answers.push(Record::from_rdata(
                    current,
                    ttl,
                    RData::CNAME(CNAME(next.clone())),
                ));
                if qtype == RecordType::CNAME {
                    break;
                }
                current = next;
            }
            None => {
                resp.answers.extend(
                    targets
                        .iter()
                        .filter_map(|t| address_rdata(t, qtype))
                        .map(|rdata| Record::from_rdata(current.clone(), ttl, rdata)),
                );
                break;
            }
        }
    }
    resp
}

fn address_rdata(target: &Target, qtype: RecordType) -> Option<RData> {
    match (target, qtype) {
        (Target::V4(ip), RecordType::A) => Some(RData::A(A(*ip))),
        (Target::V6(ip), RecordType::AAAA) => Some(RData::AAAA(AAAA(*ip))),
        _ => None,
    }
}

async fn resolve_elsewhere(
    state: &AppState,
    config: &Config,
    name: &Name,
    qtype: RecordType,
) -> Vec<Record> {
    let mut req = Message::query();
    req.metadata.recursion_desired = true;
    req.add_query(Query::query(name.clone(), qtype));
    if let Some(local) = zone::answer(config, &state.leases.read(), &req) {
        return local.answers;
    }
    match state.forwarder.resolve(&req).await {
        Some((resp, _)) => resp.answers,
        None => Vec::new(),
    }
}
