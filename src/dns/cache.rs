use std::mem::size_of;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use hickory_proto::op::{Message, Query, ResponseCode};
use hickory_proto::rr::{DNSClass, Name, RData, Record, RecordType};
use lru::LruCache;
use schemars::JsonSchema;
use serde::Serialize;

use crate::util::lock;

const MAX_TTL: u32 = 86_400;
/// LRU node, key and entry besides the message itself.
const ENTRY_OVERHEAD: usize = 128;

/// Upstream answers, least recently used evicted first once `capacity` bytes are reached.
pub struct DnsCache {
    inner: Mutex<Inner>,
}

struct Inner {
    entries: LruCache<Key, Entry>,
    used: usize,
    capacity: usize,
    hits: u64,
    misses: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Key {
    /// Compares and hashes case-insensitively.
    name: Name,
    qtype: RecordType,
    qclass: DNSClass,
    dnssec_ok: bool,
    checking_disabled: bool,
}

struct Entry {
    /// Shared, so a hit copies it after the lock is released.
    message: Arc<Message>,
    stored: Instant,
    ttl: u32,
    size: usize,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct CacheStatus {
    pub entries: usize,
    pub used_bytes: usize,
    pub capacity_bytes: usize,
    pub hits: u64,
    pub misses: u64,
}

impl DnsCache {
    pub fn new(capacity: usize) -> Self {
        Self {
            inner: Mutex::new(Inner {
                entries: LruCache::unbounded(),
                used: 0,
                capacity,
                hits: 0,
                misses: 0,
            }),
        }
    }

    pub fn get(&self, req: &Message) -> Option<Message> {
        self.get_at(req, Instant::now())
    }

    fn get_at(&self, req: &Message, now: Instant) -> Option<Message> {
        let key = Key::of(req)?;
        let mut guard = lock(&self.inner);
        let inner = &mut *guard;
        let fresh = inner
            .entries
            .get(&key)
            .map(|entry| (entry.age(now), entry))
            .filter(|(age, entry)| *age < entry.ttl)
            .map(|(age, entry)| (age, entry.message.clone()));
        let Some((age, shared)) = fresh else {
            inner.misses += 1;
            if let Some(expired) = inner.entries.pop(&key) {
                inner.used -= expired.size;
            }
            return None;
        };
        inner.hits += 1;
        drop(guard);
        let mut message = Message::clone(&shared);
        age_records(&mut message, age);
        Some(message)
    }

    pub fn insert(&self, req: &Message, resp: &Message, wire_len: usize) {
        self.insert_at(req, resp, wire_len, Instant::now());
    }

    fn insert_at(&self, req: &Message, resp: &Message, wire_len: usize, now: Instant) {
        let (Some(key), Some(ttl)) = (Key::of(req), cache_ttl(resp)) else {
            return;
        };
        let size = footprint(resp, wire_len) + key.name.len() + ENTRY_OVERHEAD;
        // Records outliving the entry would reach clients with TTLs beyond the cap.
        let mut message = resp.clone();
        for record in records_mut(&mut message) {
            record.ttl = record.ttl.min(ttl);
        }
        let message = Arc::new(message);
        let mut inner = lock(&self.inner);
        if size > inner.capacity {
            return;
        }
        let entry = Entry {
            message,
            stored: now,
            ttl,
            size,
        };
        if let Some(replaced) = inner.entries.put(key, entry) {
            inner.used -= replaced.size;
        }
        inner.used += size;
        inner.evict();
    }

    pub fn resize(&self, capacity: usize) {
        let mut inner = lock(&self.inner);
        inner.capacity = capacity;
        inner.evict();
    }

    pub fn clear(&self) {
        let mut inner = lock(&self.inner);
        inner.entries.clear();
        inner.used = 0;
    }

    pub fn status(&self) -> CacheStatus {
        let inner = lock(&self.inner);
        CacheStatus {
            entries: inner.entries.len(),
            used_bytes: inner.used,
            capacity_bytes: inner.capacity,
            hits: inner.hits,
            misses: inner.misses,
        }
    }
}

impl Inner {
    fn evict(&mut self) {
        while self.used > self.capacity {
            match self.entries.pop_lru() {
                Some((_, entry)) => self.used -= entry.size,
                None => break,
            }
        }
    }
}

impl Entry {
    fn age(&self, now: Instant) -> u32 {
        u32::try_from(now.duration_since(self.stored).as_secs()).unwrap_or(u32::MAX)
    }
}

impl Key {
    fn of(req: &Message) -> Option<Self> {
        let query = req.queries.first()?;
        let edns = req.edns.as_ref();
        Some(Self {
            name: query.name.clone(),
            qtype: query.query_type,
            qclass: query.query_class,
            dnssec_ok: edns.is_some_and(|e| e.flags().dnssec_ok),
            checking_disabled: req.metadata.checking_disabled,
        })
    }
}

/// Memory a parsed message takes: its structs, plus names and record data, which are about
/// as large as on the wire.
fn footprint(resp: &Message, wire_len: usize) -> usize {
    let records = resp.answers.len() + resp.authorities.len() + resp.additionals.len();
    size_of::<Message>()
        + resp.queries.len() * size_of::<Query>()
        + records * size_of::<Record>()
        + wire_len
}

/// Positive answers live as long as their shortest record, negative ones as the SOA says
/// (RFC 2308). Failures and truncated answers are not cached.
fn cache_ttl(resp: &Message) -> Option<u32> {
    if resp.metadata.truncation {
        return None;
    }
    let ttl = match resp.metadata.response_code {
        ResponseCode::NoError if !resp.answers.is_empty() => {
            resp.answers.iter().map(|r| r.ttl).min()
        }
        ResponseCode::NoError | ResponseCode::NXDomain => {
            resp.authorities.iter().find_map(|r| match &r.data {
                RData::SOA(soa) => Some(r.ttl.min(soa.minimum)),
                _ => None,
            })
        }
        _ => None,
    }?;
    (ttl > 0).then_some(ttl.min(MAX_TTL))
}

fn age_records(message: &mut Message, age: u32) {
    for record in records_mut(message) {
        record.ttl = record.ttl.saturating_sub(age);
    }
}

fn records_mut(message: &mut Message) -> impl Iterator<Item = &mut Record> {
    message
        .answers
        .iter_mut()
        .chain(message.authorities.iter_mut())
        .chain(message.additionals.iter_mut())
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;
    use std::time::Duration;

    use hickory_proto::op::Query;
    use hickory_proto::rr::Name;
    use hickory_proto::rr::rdata::{A, SOA};

    use super::*;

    fn request(name: &str) -> Message {
        let mut req = Message::query();
        req.add_query(Query::query(Name::from_ascii(name).unwrap(), RecordType::A));
        req
    }

    fn answer(name: &str, ttl: u32) -> Message {
        let mut resp = request(name);
        resp.answers.push(Record::from_rdata(
            Name::from_ascii(name).unwrap(),
            ttl,
            RData::A(A(Ipv4Addr::new(192, 0, 2, 1))),
        ));
        resp
    }

    #[test]
    fn serves_until_the_ttl_runs_out() {
        let cache = DnsCache::new(1 << 20);
        let start = Instant::now();
        cache.insert_at(&request("a.example"), &answer("a.example", 300), 60, start);

        let hit = cache
            .get_at(&request("A.Example"), start + Duration::from_secs(100))
            .unwrap();
        assert_eq!(hit.answers[0].ttl, 200);
        assert!(
            cache
                .get_at(&request("a.example"), start + Duration::from_secs(300))
                .is_none()
        );
        assert_eq!(cache.status().entries, 0);
        assert_eq!((cache.status().hits, cache.status().misses), (1, 1));
    }

    #[test]
    fn caches_negative_answers_by_soa() {
        let cache = DnsCache::new(1 << 20);
        let start = Instant::now();
        let mut nx = request("missing.example");
        nx.metadata.response_code = ResponseCode::NXDomain;
        let soa = SOA::new(
            Name::from_ascii("example").unwrap(),
            Name::from_ascii("hostmaster.example").unwrap(),
            1,
            3600,
            600,
            86400,
            30,
        );
        nx.authorities.push(Record::from_rdata(
            Name::from_ascii("example").unwrap(),
            900,
            RData::SOA(soa),
        ));
        cache.insert_at(&request("missing.example"), &nx, 80, start);

        assert!(
            cache
                .get_at(&request("missing.example"), start + Duration::from_secs(29))
                .is_some()
        );
        assert!(
            cache
                .get_at(&request("missing.example"), start + Duration::from_secs(30))
                .is_none()
        );
    }

    #[test]
    fn serves_no_record_longer_than_the_entry_lives() {
        let cache = DnsCache::new(1 << 20);
        let start = Instant::now();
        let mut resp = answer("a.example", 7 * MAX_TTL);
        resp.additionals.push(Record::from_rdata(
            Name::from_ascii("ns.example").unwrap(),
            7 * MAX_TTL,
            RData::A(A(Ipv4Addr::new(192, 0, 2, 53))),
        ));
        cache.insert_at(&request("a.example"), &resp, 80, start);

        let hit = cache
            .get_at(&request("a.example"), start + Duration::from_secs(100))
            .unwrap();
        assert_eq!(hit.answers[0].ttl, MAX_TTL - 100);
        assert_eq!(hit.additionals[0].ttl, MAX_TTL - 100);
    }

    #[test]
    fn skips_failures_and_answers_without_ttl() {
        let cache = DnsCache::new(1 << 20);
        let mut failed = request("x.example");
        failed.metadata.response_code = ResponseCode::ServFail;
        cache.insert(&request("x.example"), &failed, 40);
        cache.insert(&request("y.example"), &answer("y.example", 0), 40);
        assert_eq!(cache.status().entries, 0);
    }

    #[test]
    fn evicts_least_recently_used_beyond_capacity() {
        let entry =
            footprint(&answer("nN.example", 300), 100) + "nN.example.".len() + ENTRY_OVERHEAD;
        let cache = DnsCache::new(entry * 3);
        for i in 0..3 {
            let name = format!("n{i}.example");
            cache.insert(&request(&name), &answer(&name, 300), 100);
        }
        assert!(cache.get(&request("n0.example")).is_some());
        cache.insert(&request("n3.example"), &answer("n3.example", 300), 100);

        assert!(cache.get(&request("n0.example")).is_some());
        assert!(cache.get(&request("n1.example")).is_none());
        assert_eq!(cache.status().entries, 3);
        assert!(cache.status().used_bytes <= entry * 3);
    }

    #[test]
    fn disabled_when_empty() {
        let cache = DnsCache::new(0);
        cache.insert(&request("a.example"), &answer("a.example", 300), 60);
        assert!(cache.get(&request("a.example")).is_none());
    }
}
