use std::net::IpAddr;

use super::pattern::{Scope, is_valid_name};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Block,
    Allow,
    /// `$badfilter`: cancels the identical rule, whichever list it came from.
    DisableBlock,
    DisableAllow,
}

/// A rule borrowing its name from the list text; names may still contain upper case.
#[derive(Debug, PartialEq, Eq)]
pub struct Rule<'a> {
    pub action: Action,
    pub name: &'a str,
    pub scope: Scope,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Line {
    Rules,
    Comment,
    /// Regexes, wildcards, client or type modifiers, cosmetic rules: valid, but not for a DNS server.
    Unsupported,
}

const HOSTS_NOISE: &[&str] = &[
    "localhost",
    "localhost.localdomain",
    "local",
    "broadcasthost",
    "ip6-localhost",
    "ip6-loopback",
    "ip6-localnet",
    "ip6-mcastprefix",
    "ip6-allnodes",
    "ip6-allrouters",
    "ip6-allhosts",
    "0.0.0.0",
];

/// Understands hosts files, plain domain lists and the domain subset of AdBlock syntax.
pub fn parse_line<'a>(line: &'a str, mut emit: impl FnMut(Rule<'a>)) -> Line {
    let line = line.trim();
    if line.is_empty() || line.starts_with(['!', '#', '[']) {
        return Line::Comment;
    }
    if is_cosmetic(line) {
        return Line::Unsupported;
    }
    let (allow, body) = match line.strip_prefix("@@") {
        Some(rest) => (true, rest),
        None => (false, line),
    };
    if allow || body.starts_with(['|', '.']) || body.contains(['^', '$']) {
        return match adblock_rule(body, allow) {
            Some(rule) => {
                emit(rule);
                Line::Rules
            }
            None => Line::Unsupported,
        };
    }
    hosts_or_plain(line, emit)
}

fn hosts_or_plain<'a>(line: &'a str, mut emit: impl FnMut(Rule<'a>)) -> Line {
    let line = line.split_once('#').map_or(line, |(rule, _)| rule).trim();
    let mut tokens = line.split_whitespace();
    let Some(first) = tokens.next() else {
        return Line::Comment;
    };
    let block = |name| Rule {
        action: Action::Block,
        name,
        scope: Scope::Exact,
    };
    if first.parse::<IpAddr>().is_ok() {
        let mut any = false;
        for host in tokens.filter(|h| !HOSTS_NOISE.contains(h) && is_valid_name(h)) {
            emit(block(host));
            any = true;
        }
        return if any { Line::Rules } else { Line::Comment };
    }
    if tokens.next().is_none() && is_valid_name(first) {
        emit(block(first));
        return Line::Rules;
    }
    Line::Unsupported
}

fn is_cosmetic(line: &str) -> bool {
    ["##", "#@#", "#?#", "#$#", "#%#"]
        .iter()
        .any(|marker| line.contains(marker))
}

fn adblock_rule(rule: &str, allow: bool) -> Option<Rule<'_>> {
    let (body, modifiers) = rule.split_once('$').unwrap_or((rule, ""));
    let disable = match modifiers {
        "" | "important" => false,
        "badfilter" => true,
        _ => return None,
    };
    let (body, scope) = if let Some(rest) = body.strip_prefix("||") {
        (rest, Scope::WithSubdomains)
    } else if let Some(rest) = body.strip_prefix('|') {
        (rest, Scope::Exact)
    } else if let Some(rest) = body.strip_prefix('.') {
        (rest, Scope::SubdomainsOnly)
    } else {
        (body, Scope::WithSubdomains)
    };
    let name = body
        .strip_suffix("^|")
        .or_else(|| body.strip_suffix('^'))
        .or_else(|| body.strip_suffix('|'))
        .unwrap_or(body);
    if !is_valid_name(name) {
        return None;
    }
    let action = match (allow, disable) {
        (false, false) => Action::Block,
        (true, false) => Action::Allow,
        (false, true) => Action::DisableBlock,
        (true, true) => Action::DisableAllow,
    };
    Some(Rule {
        action,
        name,
        scope,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(line: &str) -> (Line, Vec<Rule<'_>>) {
        let mut out = Vec::new();
        let kind = parse_line(line, |rule| out.push(rule));
        (kind, out)
    }

    fn rule(action: Action, name: &str, scope: Scope) -> Rule<'_> {
        Rule {
            action,
            name,
            scope,
        }
    }

    #[test]
    fn adblock_rules() {
        use Action::*;
        let cases = [
            (
                "||ads.example.com^",
                rule(Block, "ads.example.com", Scope::WithSubdomains),
            ),
            (
                "||ads.example.com^$important",
                rule(Block, "ads.example.com", Scope::WithSubdomains),
            ),
            (
                "||deloton.com$important",
                rule(Block, "deloton.com", Scope::WithSubdomains),
            ),
            (
                "|exact.example.com^",
                rule(Block, "exact.example.com", Scope::Exact),
            ),
            (
                ".bbelements.com^",
                rule(Block, "bbelements.com", Scope::SubdomainsOnly),
            ),
            (
                "@@||good.example.com^",
                rule(Allow, "good.example.com", Scope::WithSubdomains),
            ),
            (
                "@@|api.example.com^|",
                rule(Allow, "api.example.com", Scope::Exact),
            ),
            (
                "||pl.ua^$badfilter",
                rule(DisableBlock, "pl.ua", Scope::WithSubdomains),
            ),
        ];
        for (line, want) in cases {
            assert_eq!(rules(line), (Line::Rules, vec![want]), "{line}");
        }
    }

    #[test]
    fn hosts_and_plain_lists() {
        let (kind, got) = rules("127.0.0.1 a.example.com B.example.com # trackers");
        assert_eq!(kind, Line::Rules);
        assert_eq!(
            got,
            [
                rule(Action::Block, "a.example.com", Scope::Exact),
                rule(Action::Block, "B.example.com", Scope::Exact)
            ]
        );
        assert_eq!(rules("127.0.0.1 localhost").0, Line::Comment);
        assert_eq!(
            rules("tracker.example.net").1,
            [rule(Action::Block, "tracker.example.net", Scope::Exact)]
        );
    }

    #[test]
    fn classifies_what_we_cannot_honour() {
        for line in ["! comment", "# comment", "[Adblock Plus 2.0]", ""] {
            assert_eq!(rules(line), (Line::Comment, vec![]), "{line}");
        }
        for line in [
            "||ads.example.com^$client=10.0.0.1",
            "||ad*.example.com^",
            "@@||cdn.us*.exponea.com^|",
            "/banner[0-9]+/",
            "example.com##.ad",
            "two words",
        ] {
            assert_eq!(rules(line), (Line::Unsupported, vec![]), "{line}");
        }
    }
}
