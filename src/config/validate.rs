use std::collections::HashSet;

use anyhow::{Context, Result, bail, ensure};
use hickory_proto::rr::Name;

use super::metrics::TOKEN_HASH_PREFIX;
use super::{
    AdminConfig, DhcpConfig, DnsConfig, FilteringConfig, MetricsConfig, NotificationsConfig,
    NtpConfig, SharedConfig, Subnet,
};
use crate::dns::filter::pattern::is_valid_name;
use crate::dns::filter::rewrites::Target;
use crate::dns::filter::{Pattern, Scope};
use crate::dns::zone::is_within;
use crate::util::is_valid_hostname;

pub const MIN_LEASE_SECS: u32 = 60;
const SMALLEST_SUBNET_PREFIX: u8 = 30;
pub const MAX_UPDATE_HOURS: u32 = 24 * 30;
pub(super) const MAX_CACHE_MIB: u32 = 1024;
/// Far beyond any real number of edits, and still exact as a JavaScript number.
const MAX_REVISION: u64 = 1 << 53;
pub const MAX_BLOCKED_TTL: u32 = 86_400;
const MAX_COMMENT_CHARS: usize = 200;
pub(super) const MIN_POLL_SECS: u64 = 16;
pub(super) const MAX_POLL_SECS: u64 = 86_400;
/// Long enough that guessing is hopeless; generated tokens have 64 characters.
const MIN_TOKEN_CHARS: usize = 16;
/// ntfy's own limit.
const MAX_TOPIC_CHARS: usize = 64;

impl SharedConfig {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.meta.revision <= MAX_REVISION,
            "meta.revision must be at most {MAX_REVISION}"
        );
        validate_admin(&self.admin)?;
        validate_domain("dns.domain", &self.dns.domain)?;
        ensure!(
            self.dns.cache_size_mib <= MAX_CACHE_MIB,
            "dns.cache_size_mib must be at most {MAX_CACHE_MIB}"
        );
        ensure!(
            !self.dns.bootstrap.is_empty()
                || !self.dns.all_upstreams().any(|u| u.needs_bootstrap()),
            "dns.bootstrap needs at least one server to look up the upstream hostnames"
        );
        validate_forwards(&self.dns)?;
        ensure!(
            self.dhcp.lease_secs >= MIN_LEASE_SECS,
            "dhcp.lease_secs must be >= {MIN_LEASE_SECS}"
        );
        validate_ntp(&self.ntp)?;
        for (i, subnet) in self.dhcp.subnets.iter().enumerate() {
            validate_subnet(subnet)?;
            ensure_no_overlap(subnet, &self.dhcp.subnets[..i])?;
        }
        validate_reservations(&self.dhcp)?;
        validate_filtering(&self.filtering)?;
        self.notifications.validate()?;
        validate_metrics(&self.metrics)
    }
}

impl NotificationsConfig {
    pub fn validate(&self) -> Result<()> {
        let ntfy = &self.ntfy;
        if ntfy.enabled {
            ensure!(
                is_http_url(&ntfy.server),
                "notifications.ntfy.server must start with http:// or https://"
            );
            ensure!(
                (1..=MAX_TOPIC_CHARS).contains(&ntfy.topic.len())
                    && ntfy
                        .topic
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'),
                "notifications.ntfy.topic must be 1 to {MAX_TOPIC_CHARS} letters, digits, - or _"
            );
        }
        let pushover = &self.pushover;
        if pushover.enabled {
            for (name, value) in [
                ("app_token", &pushover.app_token),
                ("user_key", &pushover.user_key),
            ] {
                ensure!(
                    !value.is_empty() && value.chars().all(|c| c.is_ascii_alphanumeric()),
                    "notifications.pushover.{name} must be letters and digits"
                );
            }
        }
        Ok(())
    }
}

fn validate_admin(admin: &AdminConfig) -> Result<()> {
    ensure!(
        !admin.user.trim().is_empty(),
        "admin.user must not be empty"
    );
    ensure!(
        !admin.has_broken_hash(),
        "admin.password starts like an Argon2 hash but is not a valid one"
    );
    Ok(())
}

fn validate_metrics(metrics: &MetricsConfig) -> Result<()> {
    ensure!(
        metrics.has_token() || !metrics.enabled,
        "metrics.token must be set to serve metrics"
    );
    match metrics.token.strip_prefix(TOKEN_HASH_PREFIX) {
        Some(hash) => ensure!(
            hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit()),
            "metrics.token: '{TOKEN_HASH_PREFIX}' must be followed by 64 hex digits"
        ),
        None if metrics.has_token() => ensure!(
            metrics.token.len() >= MIN_TOKEN_CHARS
                && metrics.token.chars().all(|c| c.is_ascii_graphic()),
            "metrics.token must be at least {MIN_TOKEN_CHARS} characters without spaces"
        ),
        None => {}
    }
    Ok(())
}

fn is_https_url(url: &str) -> bool {
    reqwest::Url::parse(url).is_ok_and(|u| u.scheme() == "https" && u.host().is_some())
}

fn is_http_url(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://")
}

fn validate_filtering(filtering: &FilteringConfig) -> Result<()> {
    ensure!(
        (1..=MAX_UPDATE_HOURS).contains(&filtering.update_hours),
        "filtering.update_hours must be between 1 and {MAX_UPDATE_HOURS}"
    );
    ensure!(
        filtering.blocked_ttl <= MAX_BLOCKED_TTL,
        "filtering.blocked_ttl must be at most {MAX_BLOCKED_TTL}"
    );
    let mut urls = HashSet::new();
    for list in &filtering.lists {
        ensure!(
            !list.name.trim().is_empty(),
            "filter list {} needs a name",
            list.url
        );
        ensure!(
            is_https_url(&list.url),
            "filter list '{}': URL must start with https://, as anyone on the way could change a list fetched over plain http",
            list.name
        );
        ensure!(
            urls.insert(&list.url),
            "filter list {} is listed twice",
            list.url
        );
    }
    for (kind, entries) in [
        ("allowlist", &filtering.allowlist),
        ("blocklist", &filtering.blocklist),
    ] {
        for entry in entries {
            ensure!(
                Pattern::parse(entry, Scope::WithSubdomains).is_some(),
                "{kind}: '{entry}' is not a domain or *.domain"
            );
        }
    }
    for rewrite in &filtering.rewrites {
        ensure!(
            Pattern::parse(&rewrite.domain, Scope::Exact).is_some(),
            "rewrite '{}' is not a domain or *.domain",
            rewrite.domain
        );
        ensure!(
            Target::parse(&rewrite.answer).is_some(),
            "rewrite {}: '{}' is neither an IP address nor a domain",
            rewrite.domain,
            rewrite.answer
        );
    }
    Ok(())
}

fn validate_ntp(ntp: &NtpConfig) -> Result<()> {
    ensure!(
        (MIN_POLL_SECS..=MAX_POLL_SECS).contains(&ntp.poll_secs),
        "ntp.poll_secs must be between {MIN_POLL_SECS} and {MAX_POLL_SECS}"
    );
    ensure!(
        (ntp.poll_secs..=MAX_POLL_SECS).contains(&ntp.max_poll_secs),
        "ntp.max_poll_secs must be between ntp.poll_secs and {MAX_POLL_SECS}"
    );
    let mut names = HashSet::new();
    for (kind, entries) in [("upstreams", &ntp.upstreams), ("pools", &ntp.pools)] {
        for entry in entries {
            ensure!(!entry.trim().is_empty(), "ntp.{kind}: empty entry");
            ensure!(
                names.insert(entry.to_ascii_lowercase()),
                "ntp: {entry} is listed twice"
            );
        }
    }
    Ok(())
}

fn validate_forwards(dns: &DnsConfig) -> Result<()> {
    let mut domains = HashSet::new();
    for forward in &dns.forwards {
        let domain = &forward.domain;
        ensure!(
            is_valid_name(domain),
            "dns.forwards: '{domain}' is not a domain"
        );
        ensure!(
            !is_within(domain, &dns.domain),
            "dns.forwards: {domain} is inside the local domain {}",
            dns.domain
        );
        ensure!(
            !forward.upstreams.is_empty(),
            "dns.forwards: {domain} needs at least one upstream"
        );
        ensure!(
            domains.insert(domain.to_ascii_lowercase()),
            "dns.forwards: {domain} is listed twice"
        );
    }
    Ok(())
}

fn validate_domain(field: &str, domain: &str) -> Result<()> {
    ensure!(!domain.is_empty(), "{field} must not be empty");
    Name::from_ascii(format!("{domain}."))
        .with_context(|| format!("{field} '{domain}' is not a valid name"))?;
    Ok(())
}

fn validate_subnet(subnet: &Subnet) -> Result<()> {
    let net = subnet.cidr;
    ensure!(
        net.trunc() == net,
        "subnet {net} must be a network address (did you mean {}?)",
        net.trunc()
    );
    ensure!(
        net.prefix_len() <= SMALLEST_SUBNET_PREFIX,
        "subnet {net} is too small"
    );
    ensure!(
        subnet.pool_start <= subnet.pool_end,
        "subnet {net}: pool_start must not be after pool_end"
    );
    for ip in [subnet.pool_start, subnet.pool_end] {
        ensure!(
            subnet.is_host_address(ip),
            "subnet {net}: pool address {ip} is not a usable host address"
        );
    }
    if let Some(domain) = &subnet.domain {
        validate_domain(&format!("subnet {net}: domain"), domain)?;
    }
    if let Some(secs) = subnet.lease_secs {
        ensure!(
            secs >= MIN_LEASE_SECS,
            "subnet {net}: lease_secs must be >= {MIN_LEASE_SECS}"
        );
    }
    Ok(())
}

fn ensure_no_overlap(subnet: &Subnet, others: &[Subnet]) -> Result<()> {
    let net = subnet.cidr;
    if let Some(other) = others
        .iter()
        .find(|o| o.cidr.contains(&net) || net.contains(&o.cidr))
    {
        bail!("subnet {net} overlaps with {}", other.cidr);
    }
    Ok(())
}

fn validate_reservations(dhcp: &DhcpConfig) -> Result<()> {
    let mut macs = HashSet::new();
    let mut ips = HashSet::new();
    for r in dhcp.reservations.iter() {
        ensure!(
            macs.insert(r.mac),
            "duplicate reservation for MAC {}",
            r.mac
        );
        ensure!(ips.insert(r.ip), "duplicate reservation for IP {}", r.ip);
        let subnet = dhcp
            .subnet_for(r.ip)
            .with_context(|| format!("reservation {} is not inside any subnet", r.ip))?;
        ensure!(
            subnet.is_host_address(r.ip),
            "reservation {} is not a usable host address",
            r.ip
        );
        if let Some(hostname) = &r.hostname {
            ensure!(
                is_valid_hostname(hostname),
                "reservation {}: hostname '{hostname}' must be a lowercase DNS label",
                r.ip
            );
        }
        if let Some(comment) = &r.comment {
            ensure!(
                comment.chars().count() <= MAX_COMMENT_CHARS,
                "reservation {}: comment must be at most {MAX_COMMENT_CHARS} characters",
                r.ip
            );
            ensure!(
                !comment.chars().any(char::is_control),
                "reservation {}: comment must be a single line",
                r.ip
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::config::{Config, EXAMPLE, Reservation, SharedConfig};

    fn example() -> SharedConfig {
        toml::from_str::<Config>(EXAMPLE).unwrap().shared
    }

    #[test]
    fn rejects_overlapping_subnets() {
        let mut shared = example();
        let mut overlapping = shared.dhcp.subnets[0].clone();
        overlapping.cidr = "192.168.1.0/25".parse().unwrap();
        overlapping.pool_start = "192.168.1.10".parse().unwrap();
        overlapping.pool_end = "192.168.1.20".parse().unwrap();
        shared.dhcp.subnets.push(overlapping);
        assert!(shared.validate().is_err());
    }

    #[test]
    fn rejects_duplicate_reservation_ip() {
        let mut shared = example();
        let existing = shared.dhcp.reservations.iter().next().unwrap().clone();
        shared.dhcp.reservations.upsert(Reservation {
            mac: "02:00:00:00:00:01".parse().unwrap(),
            ..existing
        });
        assert!(shared.validate().is_err());
    }

    #[test]
    fn rejects_bad_filter_entries() {
        let mut shared = example();
        shared.filtering.allowlist.push("not a domain".into());
        assert!(shared.validate().is_err());

        let mut shared = example();
        shared.filtering.rewrites.push(crate::config::Rewrite {
            domain: "*.home.example".into(),
            answer: "10.0.0.1".into(),
        });
        shared.validate().unwrap();
        shared.filtering.rewrites[0].answer = "not valid!".into();
        assert!(shared.validate().is_err());
    }

    #[test]
    fn rejects_bad_forwards() {
        let forward = |domain: &str, upstreams: &[&str]| crate::config::Forward {
            domain: domain.into(),
            upstreams: upstreams.iter().map(|u| u.parse().unwrap()).collect(),
        };
        let mut shared = example();
        shared.dns.forwards = vec![
            forward("fritz.box", &["192.168.0.1"]),
            forward("0.168.192.in-addr.arpa", &["192.168.0.1"]),
        ];
        shared.validate().unwrap();

        for bad in [
            vec![forward("fritz.box", &[])],
            vec![forward("not a domain", &["192.168.0.1"])],
            vec![forward("printer.lan", &["192.168.0.1"])],
            vec![
                forward("fritz.box", &["192.168.0.1"]),
                forward("FRITZ.box", &["192.168.0.2"]),
            ],
        ] {
            shared.dns.forwards = bad;
            assert!(shared.validate().is_err(), "{:?}", shared.dns.forwards);
        }
    }

    #[test]
    fn enabled_notification_services_need_their_settings() {
        let mut shared = example();
        shared.notifications.ntfy.enabled = true;
        assert!(shared.validate().is_err());
        shared.notifications.ntfy.topic = "gerty-0123abcd".into();
        shared.validate().unwrap();
        shared.notifications.ntfy.topic = "gerty/../x".into();
        assert!(shared.validate().is_err());

        let mut shared = example();
        shared.notifications.pushover.enabled = true;
        shared.notifications.pushover.app_token = "azGDORePK8gMaC0QOYAMyEEuzJnyUi".into();
        assert!(shared.validate().is_err());
        shared.notifications.pushover.user_key = "uQiRzpo4DXghDmr9QzzfQu27cmVRsG".into();
        shared.validate().unwrap();
    }

    #[test]
    fn enabled_metrics_need_a_long_token() {
        let mut shared = example();
        shared.metrics.enabled = true;
        assert!(shared.validate().is_err());
        shared.metrics.token = "short".into();
        assert!(shared.validate().is_err());
        shared.metrics.token = "with spaces in the middle".into();
        assert!(shared.validate().is_err());
        shared.metrics.token = "9f2c1e7a4b8d0365".into();
        shared.validate().unwrap();
        shared.metrics.token = "sha256:abc".into();
        assert!(shared.validate().is_err());
        shared.metrics.token = format!("sha256:{}", "0".repeat(64));
        shared.validate().unwrap();
    }

    #[test]
    fn rejects_reservation_outside_subnets() {
        let mut shared = example();
        shared.dhcp.reservations.upsert(Reservation {
            mac: "02:00:00:00:00:01".parse().unwrap(),
            ip: "10.99.0.1".parse().unwrap(),
            hostname: None,
            comment: None,
        });
        assert!(shared.validate().is_err());
    }

    #[test]
    fn reservation_comments_are_short_single_lines() {
        let mut shared = example();
        let existing = shared.dhcp.reservations.iter().next().unwrap().clone();
        for (comment, ok) in [
            ("Anna's laptop", true),
            ("x".repeat(200).as_str(), true),
            ("x".repeat(201).as_str(), false),
            ("two\nlines", false),
        ] {
            shared.dhcp.reservations.upsert(Reservation {
                comment: Some(comment.into()),
                ..existing.clone()
            });
            assert_eq!(shared.validate().is_ok(), ok, "{comment:?}");
        }
    }
}
