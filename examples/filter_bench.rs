//! Compiles filter lists from disk and measures memory and lookup speed.
//!
//! cargo run --release --example filter_bench -- list1.txt list2.txt ...

use std::hint::black_box;
use std::time::Instant;

use gerty::config::FilteringConfig;
use gerty::dns::filter::{FilterEngine, ListRules};

const LOOKUPS: usize = 2_000_000;

fn rss_kib() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find_map(|l| l.strip_prefix("VmRSS:"))
                .and_then(|v| v.trim().trim_end_matches(" kB").trim().parse().ok())
        })
        .unwrap_or(0)
}

/// A deterministic mix: a third listed names (with a random subdomain), the rest unlisted.
fn sample_names(texts: &[(String, String)]) -> Vec<String> {
    let listed: Vec<&str> = texts
        .iter()
        .flat_map(|(_, text)| text.lines())
        .filter_map(|l| l.strip_prefix("||").and_then(|l| l.strip_suffix('^')))
        .step_by(97)
        .collect();
    let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    (0..60_000)
        .map(|i| match i % 3 {
            0 => format!(
                "x{}.{}",
                next() % 1000,
                listed[next() as usize % listed.len()]
            ),
            1 => format!("www.site{}.example{}.com", next() % 50_000, next() % 7),
            _ => format!("api.service{}.net", next() % 80_000),
        })
        .collect()
}

fn main() {
    let paths: Vec<String> = std::env::args().skip(1).collect();
    assert!(!paths.is_empty(), "pass one or more list files");

    let texts: Vec<(String, String)> = paths
        .iter()
        .map(|p| {
            (
                p.clone(),
                std::fs::read_to_string(p).expect("readable list"),
            )
        })
        .collect();
    let names = sample_names(&texts);
    let before = rss_kib();

    let started = Instant::now();
    let (rules, counts) = ListRules::compile(
        texts
            .iter()
            .map(|(path, text)| (path.clone(), text.as_bytes())),
        texts.iter().map(|(_, text)| text.len()).sum(),
    );
    let compile = started.elapsed();
    let after = rss_kib();
    drop(texts);
    let tables = rules.heap_bytes() / 1024;

    let engine = FilterEngine::new(&FilteringConfig::default());
    let block_rules = rules.block.len();
    engine.install_lists(rules, Vec::new());

    let started = Instant::now();
    let mut blocked = 0usize;
    for i in 0..LOOKUPS {
        blocked += usize::from(black_box(engine.check(&names[i % names.len()])).is_blocked());
    }
    let elapsed = started.elapsed();

    println!("lists:          {paths:?}");
    println!("rules per list: {counts:?}");
    println!("block rules:    {block_rules}");
    println!("compile time:   {compile:.2?}");
    println!(
        "memory:         {tables} KiB in rule tables, process grew by {} KiB",
        after.saturating_sub(before)
    );
    println!(
        "lookups:        {:.0} ns each, {:.1} M/s single-threaded ({:.1}% blocked)",
        elapsed.as_nanos() as f64 / LOOKUPS as f64,
        LOOKUPS as f64 / elapsed.as_secs_f64() / 1e6,
        blocked as f64 * 100.0 / LOOKUPS as f64
    );
}
