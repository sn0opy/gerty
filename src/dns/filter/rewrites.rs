use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use hickory_proto::rr::Name;

use super::pattern::{Pattern, Scope, normalize, suffixes};
use crate::config::Rewrite;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    V4(Ipv4Addr),
    V6(Ipv6Addr),
    Cname(Name),
}

impl Target {
    pub fn parse(answer: &str) -> Option<Self> {
        let answer = answer.trim();
        if let Ok(ip) = answer.parse::<IpAddr>() {
            return Some(match ip {
                IpAddr::V4(v4) => Self::V4(v4),
                IpAddr::V6(v6) => Self::V6(v6),
            });
        }
        let name = normalize(answer)?;
        Name::from_ascii(format!("{name}.")).ok().map(Self::Cname)
    }
}

/// Exact names win over wildcards, and longer wildcards over shorter ones.
#[derive(Debug, Default)]
pub struct RewriteTable {
    exact: HashMap<Box<str>, Vec<Target>>,
    wildcard: HashMap<Box<str>, Vec<Target>>,
}

impl RewriteTable {
    pub fn build(rewrites: &[Rewrite]) -> Self {
        let mut table = Self::default();
        for rewrite in rewrites {
            let (Some(pattern), Some(target)) = (
                Pattern::parse(&rewrite.domain, Scope::Exact),
                Target::parse(&rewrite.answer),
            ) else {
                continue;
            };
            let map = match pattern.scope {
                Scope::SubdomainsOnly => &mut table.wildcard,
                _ => &mut table.exact,
            };
            map.entry(pattern.name).or_default().push(target);
        }
        table
    }

    pub fn find(&self, name: &str) -> Option<&[Target]> {
        if let Some(targets) = self.exact.get(name) {
            return Some(targets);
        }
        suffixes(name)
            .skip(1)
            .find_map(|parent| self.wildcard.get(parent))
            .map(Vec::as_slice)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(entries: &[(&str, &str)]) -> RewriteTable {
        let rewrites: Vec<_> = entries
            .iter()
            .map(|(domain, answer)| Rewrite {
                domain: (*domain).into(),
                answer: (*answer).into(),
            })
            .collect();
        RewriteTable::build(&rewrites)
    }

    #[test]
    fn exact_beats_wildcard() {
        let t = table(&[
            ("*.example.com", "10.0.0.1"),
            ("www.example.com", "10.0.0.2"),
            ("*.dev.example.com", "10.0.0.3"),
        ]);
        let v4 = |s: &str| Target::V4(s.parse().unwrap());
        assert_eq!(t.find("www.example.com"), Some(&[v4("10.0.0.2")][..]));
        assert_eq!(t.find("api.example.com"), Some(&[v4("10.0.0.1")][..]));
        assert_eq!(t.find("a.dev.example.com"), Some(&[v4("10.0.0.3")][..]));
        assert_eq!(t.find("example.com"), None);
    }

    #[test]
    fn parses_targets() {
        assert!(matches!(Target::parse("::1"), Some(Target::V6(_))));
        assert!(matches!(
            Target::parse("Host.Example.com"),
            Some(Target::Cname(_))
        ));
        assert!(Target::parse("not a name").is_none());
    }
}
