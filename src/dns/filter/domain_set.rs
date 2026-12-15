use std::collections::HashSet;

use super::fingerprint::{self, Suffixes};
use super::pattern::Scope;

const NONE: u16 = u16::MAX;
const EXACT: usize = 0;
const WITH_SUBDOMAINS: usize = 1;
const SUBDOMAINS_ONLY: usize = 2;
const MAX_INDEX_BITS: u32 = 16;

fn slot(scope: Scope) -> usize {
    match scope {
        Scope::Exact => EXACT,
        Scope::WithSubdomains => WITH_SUBDOMAINS,
        Scope::SubdomainsOnly => SUBDOMAINS_ONLY,
    }
}

/// A domain fingerprint with one value per scope, packed into 14 bytes.
#[derive(Clone, Copy, Debug)]
#[repr(C, packed(2))]
struct Entry {
    key: u64,
    values: [u16; 3],
}

/// Domain patterns stored as sorted fingerprints. The most specific matching pattern wins.
#[derive(Debug)]
pub struct DomainSet {
    shift: u32,
    index: Vec<u32>,
    entries: Vec<Entry>,
}

impl Default for DomainSet {
    fn default() -> Self {
        DomainSetBuilder::default().build()
    }
}

impl DomainSet {
    pub fn find(&self, name: &Suffixes) -> Option<u16> {
        name.iter().find_map(|(depth, key)| {
            let values = self.get(key)?;
            let candidates = if depth == 0 {
                [values[EXACT], values[WITH_SUBDOMAINS]]
            } else {
                [values[WITH_SUBDOMAINS], values[SUBDOMAINS_ONLY]]
            };
            candidates.into_iter().find(|v| *v != NONE)
        })
    }

    fn get(&self, key: u64) -> Option<[u16; 3]> {
        let bucket = (key >> self.shift) as usize;
        let start = self.index[bucket] as usize;
        let end = self.index[bucket + 1] as usize;
        let entry = self.entries[start..end].iter().find(|e| e.key == key)?;
        Some(entry.values)
    }

    pub fn heap_bytes(&self) -> usize {
        self.index.capacity() * size_of::<u32>() + self.entries.capacity() * size_of::<Entry>()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Collects patterns into the buffer that becomes the set, so building needs no second copy.
#[derive(Debug, Default)]
pub struct DomainSetBuilder {
    entries: Vec<Entry>,
    disabled: HashSet<(u64, usize)>,
}

impl DomainSetBuilder {
    /// Reserving the final size up front keeps the allocator from holding on to growth buffers.
    pub fn with_capacity(patterns: usize) -> Self {
        Self {
            entries: Vec::with_capacity(patterns),
            disabled: HashSet::new(),
        }
    }

    /// A pattern inserted more than once keeps its lowest value.
    pub fn insert(&mut self, name: &str, scope: Scope, value: u16) {
        let mut values = [NONE; 3];
        values[slot(scope)] = value.min(NONE - 1);
        self.entries.push(Entry {
            key: fingerprint::of(name),
            values,
        });
    }

    /// Drops the pattern no matter which list added it, like AdGuard's `$badfilter`.
    pub fn disable(&mut self, name: &str, scope: Scope) {
        self.disabled.insert((fingerprint::of(name), slot(scope)));
    }

    pub fn build(self) -> DomainSet {
        let Self {
            mut entries,
            disabled,
        } = self;
        if !disabled.is_empty() {
            entries.retain(|e| {
                let (key, values) = (e.key, e.values);
                (0..3).all(|s| values[s] == NONE || !disabled.contains(&(key, s)))
            });
        }
        entries.sort_unstable_by_key(|e| e.key);
        entries.dedup_by(|later, kept| {
            if later.key != kept.key {
                return false;
            }
            let (a, b) = (later.values, kept.values);
            kept.values = [a[0].min(b[0]), a[1].min(b[1]), a[2].min(b[2])];
            true
        });
        entries.shrink_to_fit();

        let bits = (usize::BITS - entries.len().leading_zeros()).clamp(1, MAX_INDEX_BITS);
        let shift = u64::BITS - bits;
        let buckets = 1usize << bits;
        let mut index = Vec::with_capacity(buckets + 1);
        let mut position = 0;
        for bucket in 0..=buckets {
            while position < entries.len() && ((entries[position].key >> shift) as usize) < bucket {
                position += 1;
            }
            index.push(u32::try_from(position).unwrap_or(u32::MAX));
        }
        DomainSet {
            shift,
            index,
            entries,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(patterns: &[(&str, Scope)]) -> DomainSet {
        let mut builder = DomainSetBuilder::default();
        for (i, (name, scope)) in patterns.iter().enumerate() {
            builder.insert(name, *scope, i as u16);
        }
        builder.build()
    }

    fn find(set: &DomainSet, name: &str) -> Option<u16> {
        set.find(&Suffixes::of(name))
    }

    #[test]
    fn exact_only_matches_itself() {
        let s = set(&[("ads.example.com", Scope::Exact)]);
        assert_eq!(find(&s, "ads.example.com"), Some(0));
        assert_eq!(find(&s, "x.ads.example.com"), None);
        assert_eq!(find(&s, "example.com"), None);
    }

    #[test]
    fn subtree_includes_apex() {
        let s = set(&[("example.com", Scope::WithSubdomains)]);
        assert_eq!(find(&s, "example.com"), Some(0));
        assert_eq!(find(&s, "a.b.example.com"), Some(0));
        assert_eq!(find(&s, "badexample.com"), None);
    }

    #[test]
    fn wildcard_excludes_apex() {
        let s = set(&[("example.com", Scope::SubdomainsOnly)]);
        assert_eq!(find(&s, "example.com"), None);
        assert_eq!(find(&s, "www.example.com"), Some(0));
    }

    #[test]
    fn most_specific_wins_and_first_insert_wins() {
        let s = set(&[
            ("example.com", Scope::WithSubdomains),
            ("cdn.example.com", Scope::SubdomainsOnly),
            ("example.com", Scope::WithSubdomains),
        ]);
        assert_eq!(find(&s, "x.cdn.example.com"), Some(1));
        assert_eq!(find(&s, "cdn.example.com"), Some(0));
        assert_eq!(s.len(), 2);
    }

    #[test]
    fn disabled_patterns_are_dropped() {
        let mut builder = DomainSetBuilder::default();
        builder.insert("ads.example.com", Scope::WithSubdomains, 0);
        builder.insert("ads.example.com", Scope::Exact, 1);
        builder.disable("ads.example.com", Scope::WithSubdomains);
        let s = builder.build();
        assert_eq!(find(&s, "ads.example.com"), Some(1));
        assert_eq!(find(&s, "x.ads.example.com"), None);
    }

    #[test]
    fn many_entries_stay_findable() {
        let names: Vec<String> = (0..50_000)
            .map(|i| format!("host{i}.example.net"))
            .collect();
        let mut builder = DomainSetBuilder::default();
        for name in &names {
            builder.insert(name, Scope::Exact, 7);
        }
        let s = builder.build();
        assert!(names.iter().all(|n| find(&s, n) == Some(7)));
        assert_eq!(find(&s, "host50000.example.net"), None);
        assert!(DomainSet::default().is_empty());
    }
}
