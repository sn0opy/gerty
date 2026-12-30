use std::borrow::Cow;
use std::fmt;
use std::net::{IpAddr, SocketAddr};
use std::str::FromStr;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Serialize};

use crate::dns::filter::pattern::is_valid_name;

pub const DNS_PORT: u16 = 53;
pub const DOT_PORT: u16 = 853;

/// An upstream resolver: `1.1.1.1`, `udp://…`, `tcp://…`, `tls://host[:port]` or an `https://` URL.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum Upstream {
    Udp(SocketAddr),
    Tcp(SocketAddr),
    Tls { host: Host, port: u16 },
    Https(String),
}

impl JsonSchema for Upstream {
    fn schema_name() -> Cow<'static, str> {
        "Upstream".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "type": "string",
            "description": "Resolver address or udp://, tcp://, tls:// or https:// URL.",
            "examples": ["9.9.9.9", "tls://dns.quad9.net"]
        })
    }
}

/// Which upstream answers a query. Upstreams that just failed come last with every strategy.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum UpstreamStrategy {
    /// The one with the lowest latency; now and then another, to keep its latency known.
    #[default]
    Fastest,
    RoundRobin,
    /// The first in the list, the others only when it fails.
    InOrder,
    /// All at once; the first answer wins.
    Parallel,
}

impl UpstreamStrategy {
    pub const ALL: [Self; 4] = [
        Self::Fastest,
        Self::RoundRobin,
        Self::InOrder,
        Self::Parallel,
    ];
}

/// Sends a domain and its subdomains to their own resolvers, e.g. a router's local zone.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Forward {
    pub domain: String,
    pub upstreams: Vec<Upstream>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Host {
    Ip(IpAddr),
    Name(String),
}

impl Upstream {
    /// Hostnames of encrypted upstreams are looked up through the bootstrap servers.
    pub fn needs_bootstrap(&self) -> bool {
        match self {
            Upstream::Udp(_) | Upstream::Tcp(_) => false,
            Upstream::Tls { host, .. } => matches!(host, Host::Name(_)),
            Upstream::Https(url) => reqwest::Url::parse(url)
                .ok()
                .and_then(|u| u.host_str().map(|h| h.parse::<IpAddr>().is_err()))
                .unwrap_or(false),
        }
    }
}

impl FromStr for Upstream {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let text = text.trim();
        let invalid = || format!("invalid upstream {text:?}");
        if text.starts_with("https://") {
            let url = reqwest::Url::parse(text).map_err(|e| format!("{}: {e}", invalid()))?;
            let host = url.host_str().ok_or_else(invalid)?;
            let host = host.trim_start_matches('[').trim_end_matches(']');
            if host.parse::<IpAddr>().is_err() && !is_valid_name(host) {
                return Err(invalid());
            }
            return Ok(Upstream::Https(text.to_string()));
        }
        if let Some(rest) = text.strip_prefix("tls://") {
            let (host, port) = split_host_port(rest, DOT_PORT).ok_or_else(invalid)?;
            let host = match host.parse() {
                Ok(ip) => Host::Ip(ip),
                Err(_) if is_valid_name(host) => Host::Name(host.to_ascii_lowercase()),
                Err(_) => return Err(invalid()),
            };
            return Ok(Upstream::Tls { host, port });
        }
        let (tcp, rest) = match text.strip_prefix("tcp://") {
            Some(rest) => (true, rest),
            None => (false, text.strip_prefix("udp://").unwrap_or(text)),
        };
        let (host, port) = split_host_port(rest, DNS_PORT).ok_or_else(invalid)?;
        let ip: IpAddr = host
            .parse()
            .map_err(|_| format!("{}: plain DNS needs an IP address", invalid()))?;
        let addr = SocketAddr::new(ip, port);
        Ok(if tcp {
            Upstream::Tcp(addr)
        } else {
            Upstream::Udp(addr)
        })
    }
}

/// Accepts `host`, `host:port`, `v6`, `[v6]` and `[v6]:port`.
fn split_host_port(text: &str, default_port: u16) -> Option<(&str, u16)> {
    if text.is_empty() || text.contains('/') {
        return None;
    }
    if let Some(rest) = text.strip_prefix('[') {
        let (host, after) = rest.split_once(']')?;
        return match after {
            "" => Some((host, default_port)),
            _ => Some((host, after.strip_prefix(':')?.parse().ok()?)),
        };
    }
    match text.matches(':').count() {
        0 => Some((text, default_port)),
        1 => {
            let (host, port) = text.split_once(':')?;
            Some((host, port.parse().ok()?))
        }
        _ => Some((text, default_port)),
    }
}

impl TryFrom<String> for Upstream {
    type Error = String;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        text.parse()
    }
}

impl From<Upstream> for String {
    fn from(upstream: Upstream) -> Self {
        upstream.to_string()
    }
}

impl fmt::Display for Upstream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Upstream::Udp(addr) => write_addr(f, addr.ip(), addr.port(), DNS_PORT),
            Upstream::Tcp(addr) => {
                f.write_str("tcp://")?;
                write_addr(f, addr.ip(), addr.port(), DNS_PORT)
            }
            Upstream::Tls { host, port } => {
                f.write_str("tls://")?;
                match host {
                    Host::Ip(IpAddr::V6(ip)) if *port == DOT_PORT => write!(f, "[{ip}]"),
                    Host::Ip(ip) => write_addr(f, *ip, *port, DOT_PORT),
                    Host::Name(name) if *port == DOT_PORT => f.write_str(name),
                    Host::Name(name) => write!(f, "{name}:{port}"),
                }
            }
            Upstream::Https(url) => f.write_str(url),
        }
    }
}

fn write_addr(f: &mut fmt::Formatter<'_>, ip: IpAddr, port: u16, default: u16) -> fmt::Result {
    if port == default {
        write!(f, "{ip}")
    } else {
        write!(f, "{}", SocketAddr::new(ip, port))
    }
}

impl fmt::Display for Host {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Host::Ip(ip) => write!(f, "{ip}"),
            Host::Name(name) => f.write_str(name),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trip(text: &str) -> String {
        text.parse::<Upstream>().unwrap().to_string()
    }

    #[test]
    fn parses_and_prints_every_kind() {
        for text in [
            "1.1.1.1",
            "127.0.0.1:5353",
            "2606:4700::1111",
            "[2606:4700::1111]:5353",
            "tcp://9.9.9.9",
            "tls://1.1.1.1",
            "tls://dns.quad9.net",
            "tls://dns.example:8853",
            "tls://[2620:fe::fe]",
            "https://cloudflare-dns.com/dns-query",
        ] {
            assert_eq!(round_trip(text), text);
        }
        assert_eq!(round_trip("udp://1.1.1.1:53"), "1.1.1.1");
        assert_eq!(round_trip("tls://DNS.Quad9.net:853"), "tls://dns.quad9.net");
    }

    #[test]
    fn rejects_bad_upstreams() {
        for text in [
            "",
            "dns.google",
            "tcp://dns.google",
            "tls://",
            "tls://bad_host!",
            "https://",
            "1.1.1.1:99999",
            "quic://dns.adguard.com",
        ] {
            assert!(text.parse::<Upstream>().is_err(), "{text}");
        }
    }

    #[test]
    fn hostnames_need_bootstrap() {
        let needs = |t: &str| t.parse::<Upstream>().unwrap().needs_bootstrap();
        assert!(needs("tls://dns.quad9.net"));
        assert!(needs("https://dns.google/dns-query"));
        assert!(!needs("tls://9.9.9.9"));
        assert!(!needs("https://1.1.1.1/dns-query"));
        assert!(!needs("8.8.8.8"));
    }
}
