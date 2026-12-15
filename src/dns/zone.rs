use std::net::Ipv4Addr;

use hickory_proto::op::{Message, ResponseCode};
use hickory_proto::rr::rdata::{A, PTR};
use hickory_proto::rr::{Name, RData, Record, RecordType};

use super::records::{lookup_host, lookup_ptr, parse_reverse_name, reverse_zone, soa};
use super::response;
use crate::config::Config;
use crate::leases::LeaseTable;

enum Outcome {
    Answer(Box<Record>),
    NoData,
    NxDomain,
}

impl Outcome {
    fn answer(record: Record) -> Self {
        Self::Answer(Box::new(record))
    }
}

/// Answers for the local domain and the reverse zones of our subnets; `None` if the name is not ours.
pub fn answer(config: &Config, leases: &LeaseTable, req: &Message) -> Option<Message> {
    let query = req.queries.first()?;
    let qname = query.name.to_lowercase();
    let qtype = query.query_type;
    let domain = Name::from_ascii(format!("{}.", config.shared.dns.domain))
        .ok()?
        .to_lowercase();

    let (zone, outcome) = if domain.zone_of(&qname) {
        let outcome = forward_lookup(config, leases, &domain, qname, qtype);
        (domain, outcome)
    } else {
        let ip = parse_reverse_name(&qname)?;
        let subnet = config.shared.dhcp.subnet_for(ip)?;
        (
            reverse_zone(&subnet.cidr),
            reverse_lookup(config, leases, ip, qname, qtype),
        )
    };
    Some(respond(req, config, zone, outcome))
}

/// Cheap check on a normalized name, so the lease table is locked only for names that can be
/// ours.
pub fn is_local(config: &Config, name: &str) -> bool {
    is_within(name, &config.shared.dns.domain) || is_within(name, "in-addr.arpa")
}

/// Whether `name` is `zone` or below it, ignoring ASCII case.
pub fn is_within(name: &str, zone: &str) -> bool {
    let (name, zone) = (name.as_bytes(), zone.as_bytes());
    name.len().checked_sub(zone.len()).is_some_and(|split| {
        name[split..].eq_ignore_ascii_case(zone) && (split == 0 || name[split - 1] == b'.')
    })
}

fn forward_lookup(
    config: &Config,
    leases: &LeaseTable,
    domain: &Name,
    qname: Name,
    qtype: RecordType,
) -> Outcome {
    if qname == *domain {
        return match qtype {
            RecordType::SOA => Outcome::answer(soa(config, qname)),
            _ => Outcome::NoData,
        };
    }
    let Some(ip) = host_label(domain, &qname).and_then(|host| lookup_host(config, leases, &host))
    else {
        return Outcome::NxDomain;
    };
    match qtype {
        RecordType::A | RecordType::ANY => Outcome::answer(Record::from_rdata(
            qname,
            config.shared.dns.ttl,
            RData::A(A(ip)),
        )),
        _ => Outcome::NoData,
    }
}

fn reverse_lookup(
    config: &Config,
    leases: &LeaseTable,
    ip: Ipv4Addr,
    qname: Name,
    qtype: RecordType,
) -> Outcome {
    let Some(host) = lookup_ptr(config, leases, ip) else {
        return Outcome::NxDomain;
    };
    if !matches!(qtype, RecordType::PTR | RecordType::ANY) {
        return Outcome::NoData;
    }
    match Name::from_ascii(format!("{host}.{}.", config.shared.dns.domain)) {
        Ok(target) => Outcome::answer(Record::from_rdata(
            qname,
            config.shared.dns.ttl,
            RData::PTR(PTR(target)),
        )),
        Err(_) => Outcome::NxDomain,
    }
}

fn host_label(domain: &Name, qname: &Name) -> Option<String> {
    if qname.num_labels() != domain.num_labels() + 1 {
        return None;
    }
    let label = qname.iter().next()?;
    Some(String::from_utf8_lossy(label).to_ascii_lowercase())
}

fn respond(req: &Message, config: &Config, zone: Name, outcome: Outcome) -> Message {
    let mut resp = response::authoritative(req);
    match outcome {
        Outcome::Answer(record) => resp.answers.push(*record),
        Outcome::NoData => resp.authorities.push(soa(config, zone)),
        Outcome::NxDomain => {
            resp.metadata.response_code = ResponseCode::NXDomain;
            resp.authorities.push(soa(config, zone));
        }
    }
    resp
}
