use std::io::BufRead;

use schemars::JsonSchema;
use serde::Serialize;

use super::domain_set::{DomainSet, DomainSetBuilder};
use super::list_syntax::{Action, Line, parse_line};
use super::pattern::{Pattern, Scope};
use super::rewrites::RewriteTable;
use crate::config::FilteringConfig;

/// The parts of the filter that come from the shared configuration.
#[derive(Debug, Default)]
pub struct UserRules {
    pub allow: DomainSet,
    pub block: DomainSet,
    pub rewrites: RewriteTable,
}

impl UserRules {
    pub fn build(config: &FilteringConfig) -> Self {
        Self {
            allow: domain_set(&config.allowlist),
            block: domain_set(&config.blocklist),
            rewrites: RewriteTable::build(&config.rewrites),
        }
    }
}

fn domain_set(entries: &[String]) -> DomainSet {
    let mut builder = DomainSetBuilder::default();
    for pattern in entries
        .iter()
        .filter_map(|e| Pattern::parse(e, Scope::WithSubdomains))
    {
        builder.insert(&pattern.name, pattern.scope, 0);
    }
    builder.build()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, JsonSchema)]
pub struct ListCounts {
    pub rules: usize,
    pub unsupported: usize,
}

const MIN_BYTES_PER_RULE: usize = 16;

/// Rules from downloaded lists; values index into `urls`.
#[derive(Debug, Default)]
pub struct ListRules {
    pub urls: Vec<String>,
    pub block: DomainSet,
    pub allow: DomainSet,
}

impl ListRules {
    pub fn heap_bytes(&self) -> usize {
        self.block.heap_bytes() + self.allow.heap_bytes()
    }

    /// Streams the lists line by line so their text never has to be held in memory.
    /// `total_bytes` is the combined size of the lists, used to size the rule table.
    pub fn compile<R: BufRead>(
        lists: impl IntoIterator<Item = (String, R)>,
        total_bytes: usize,
    ) -> (Self, Vec<ListCounts>) {
        let mut block = DomainSetBuilder::with_capacity(total_bytes / MIN_BYTES_PER_RULE);
        let mut allow = DomainSetBuilder::default();
        let mut urls = Vec::new();
        let mut counts = Vec::new();
        let mut buf = Vec::new();
        for (index, (url, mut reader)) in lists.into_iter().enumerate() {
            let index = u16::try_from(index).unwrap_or(u16::MAX);
            let mut count = ListCounts::default();
            loop {
                buf.clear();
                if !matches!(reader.read_until(b'\n', &mut buf), Ok(1..)) {
                    break;
                }
                let line = String::from_utf8_lossy(&buf);
                let kind = parse_line(line.trim_end(), |rule| {
                    count.rules += 1;
                    match rule.action {
                        Action::Block => block.insert(rule.name, rule.scope, index),
                        Action::Allow => allow.insert(rule.name, rule.scope, index),
                        Action::DisableBlock => block.disable(rule.name, rule.scope),
                        Action::DisableAllow => allow.disable(rule.name, rule.scope),
                    }
                });
                if kind == Line::Unsupported {
                    count.unsupported += 1;
                }
            }
            counts.push(count);
            urls.push(url);
        }
        let rules = Self {
            urls,
            block: block.build(),
            allow: allow.build(),
        };
        (rules, counts)
    }
}
