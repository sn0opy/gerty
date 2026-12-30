mod compiled;
mod domain_set;
mod fingerprint;
mod list_syntax;
pub mod lists;
pub mod pattern;
pub mod rewrites;

use std::sync::{Arc, Mutex, RwLock};

use schemars::JsonSchema;
use serde::Serialize;
use tokio::sync::Notify;

pub use compiled::{ListCounts, ListRules, UserRules};
use fingerprint::Suffixes;
pub use lists::ListStatus;
pub use pattern::{Pattern, Scope};

use crate::config::FilteringConfig;
use crate::util::{lock, read, write};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Allowlist,
    Blocklist,
    List(u16),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Allowed(Source),
    Blocked(Source),
    Unlisted,
}

impl Verdict {
    pub fn is_blocked(self) -> bool {
        matches!(self, Self::Blocked(_))
    }
}

pub struct FilterEngine {
    user: RwLock<Arc<UserRules>>,
    lists: RwLock<Arc<ListRules>>,
    status: Mutex<Vec<ListStatus>>,
    pub refresh: Notify,
    pub lists_changed: Notify,
}

impl FilterEngine {
    pub fn new(config: &FilteringConfig) -> Self {
        Self {
            user: RwLock::new(Arc::new(UserRules::build(config))),
            lists: RwLock::new(Arc::default()),
            status: Mutex::default(),
            refresh: Notify::new(),
            lists_changed: Notify::new(),
        }
    }

    pub fn apply_config(&self, previous: &FilteringConfig, next: &FilteringConfig) {
        if previous == next {
            return;
        }
        *write(&self.user) = Arc::new(UserRules::build(next));
        if (&previous.lists, previous.update_hours) != (&next.lists, next.update_hours) {
            self.lists_changed.notify_one();
        }
    }

    pub fn install_lists(&self, rules: ListRules, status: Vec<ListStatus>) {
        *write(&self.lists) = Arc::new(rules);
        *lock(&self.status) = status;
    }

    pub fn set_status(&self, status: Vec<ListStatus>) {
        *lock(&self.status) = status;
    }

    pub fn user_rules(&self) -> Arc<UserRules> {
        read(&self.user).clone()
    }

    pub fn list_status(&self) -> Vec<ListStatus> {
        lock(&self.status).clone()
    }

    /// The user's allowlist beats everything, then the user's blocklist, then list exceptions.
    pub fn check(&self, name: &str) -> Verdict {
        let name = Suffixes::of(name);
        {
            let user = read(&self.user);
            if user.allow.find(&name).is_some() {
                return Verdict::Allowed(Source::Allowlist);
            }
            if user.block.find(&name).is_some() {
                return Verdict::Blocked(Source::Blocklist);
            }
        }
        let lists = read(&self.lists);
        if let Some(index) = lists.allow.find(&name) {
            return Verdict::Allowed(Source::List(index));
        }
        match lists.block.find(&name) {
            Some(index) => Verdict::Blocked(Source::List(index)),
            None => Verdict::Unlisted,
        }
    }

    pub fn describe(&self, source: Source) -> SourceInfo {
        match source {
            Source::Allowlist => SourceInfo::Allowlist,
            Source::Blocklist => SourceInfo::Blocklist,
            Source::List(index) => SourceInfo::List {
                url: read(&self.lists)
                    .urls
                    .get(usize::from(index))
                    .cloned()
                    .unwrap_or_default(),
            },
        }
    }
}

#[derive(Serialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SourceInfo {
    Allowlist,
    Blocklist,
    List { url: String },
}

#[cfg(test)]
mod tests {
    use super::*;

    fn engine() -> FilterEngine {
        let config = FilteringConfig {
            allowlist: vec!["good.ads.example".into()],
            blocklist: vec!["*.tracker.example".into()],
            ..Default::default()
        };
        let engine = FilterEngine::new(&config);
        let (rules, _) = ListRules::compile(
            [(
                "list".to_string(),
                "||ads.example^\n@@||fine.ads.example^\n".as_bytes(),
            )],
            0,
        );
        engine.install_lists(rules, Vec::new());
        engine
    }

    #[test]
    fn precedence() {
        let e = engine();
        assert_eq!(e.check("x.ads.example"), Verdict::Blocked(Source::List(0)));
        assert_eq!(
            e.check("fine.ads.example"),
            Verdict::Allowed(Source::List(0))
        );
        assert_eq!(
            e.check("good.ads.example"),
            Verdict::Allowed(Source::Allowlist)
        );
        assert_eq!(
            e.check("a.tracker.example"),
            Verdict::Blocked(Source::Blocklist)
        );
        assert_eq!(e.check("tracker.example"), Verdict::Unlisted);
    }
}
