use std::collections::HashMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::{Duration, UNIX_EPOCH};

use anyhow::{Context, Result, ensure};
use schemars::JsonSchema;
use serde::Serialize;
use tracing::{info, warn};

use crate::mac::MacAddr;
use crate::state::AppState;
use crate::util::http::{USER_AGENT, read_capped};
use crate::util::{atomic_write, now_secs, read, write};

/// Wireshark's copy of the IEEE registry; its maintainers ask for at most one download a week.
const SOURCE: &str = "https://www.wireshark.org/download/automated/data/manuf";
const FILE: &str = "vendors.txt";
const MAX_AGE_SECS: u64 = 30 * 86_400;
const CHECK_INTERVAL: Duration = Duration::from_secs(86_400);
const RETRY_AFTER_FAILURE: Duration = Duration::from_secs(6 * 3600);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_BYTES: usize = 16 << 20;
/// The registry has about 59,000 entries; far fewer means the download was something else.
const MIN_PREFIXES: usize = 10_000;
/// The longest names in the registry are around 100 bytes.
const MAX_NAME_LEN: usize = 128;
/// Large blocks are registered by their first 24 bits, smaller ones by 28 or 36.
const PREFIX_BITS: [u8; 3] = [36, 28, 24];

pub struct Vendors {
    path: PathBuf,
    table: RwLock<Arc<VendorTable>>,
    status: RwLock<VendorStatus>,
}

#[derive(Clone, Debug, Default, Serialize, JsonSchema)]
pub struct VendorStatus {
    pub prefixes: usize,
    pub updated_at: Option<u64>,
    pub error: Option<String>,
}

/// Sorted prefixes pointing into one buffer of distinct names. Many prefixes share a vendor,
/// so this takes a fraction of the memory of a map with a string per entry.
#[derive(Default)]
pub struct VendorTable {
    /// `bits << 48 | prefix`, sorted.
    prefixes: Vec<u64>,
    /// Where each prefix's name starts in `names`.
    offsets: Vec<u32>,
    /// Names, each ended by a newline.
    names: String,
}

impl VendorTable {
    fn parse(bytes: &[u8]) -> Self {
        let text = String::from_utf8_lossy(bytes);
        let mut entries: Vec<(u64, &str)> = text.lines().filter_map(parse_line).collect();
        entries.sort_unstable_by_key(|(prefix, _)| *prefix);
        entries.dedup_by_key(|(prefix, _)| *prefix);
        let mut table = Self::default();
        let mut known: HashMap<&str, u32> = HashMap::new();
        for (prefix, name) in entries {
            let offset = *known.entry(name).or_insert_with(|| {
                let offset = table.names.len() as u32;
                table.names.push_str(name);
                table.names.push('\n');
                offset
            });
            table.prefixes.push(prefix);
            table.offsets.push(offset);
        }
        table.names.shrink_to_fit();
        table
    }

    fn checked(bytes: &[u8]) -> Result<Self> {
        let table = Self::parse(bytes);
        let prefixes = table.len();
        ensure!(
            prefixes >= MIN_PREFIXES,
            "the download has only {prefixes} entries; keeping the current list"
        );
        Ok(table)
    }

    pub fn len(&self) -> usize {
        self.prefixes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.prefixes.is_empty()
    }

    pub fn lookup(&self, mac: MacAddr) -> Option<&str> {
        let value = mac.to_u64();
        let i = PREFIX_BITS
            .iter()
            .find_map(|&bits| self.prefixes.binary_search(&key(value, bits)).ok())?;
        let name = &self.names[self.offsets[i] as usize..];
        name.split('\n').next()
    }
}

impl Vendors {
    pub fn open(state_dir: &Path) -> Self {
        let path = state_dir.join(FILE);
        let (table, error) = match std::fs::read(&path) {
            Ok(bytes) => (VendorTable::parse(&bytes), None),
            Err(e) if e.kind() == ErrorKind::NotFound => (VendorTable::default(), None),
            Err(e) => {
                let error = format!("reading {}: {e}", path.display());
                warn!("device vendor list: {error}");
                (VendorTable::default(), Some(error))
            }
        };
        let status = VendorStatus {
            prefixes: table.len(),
            updated_at: modified_secs(&path),
            error,
        };
        Self {
            path,
            table: RwLock::new(Arc::new(table)),
            status: RwLock::new(status),
        }
    }

    pub fn table(&self) -> Arc<VendorTable> {
        read(&self.table).clone()
    }

    pub fn status(&self) -> VendorStatus {
        read(&self.status).clone()
    }

    fn is_due(&self) -> bool {
        let status = read(&self.status);
        status.prefixes < MIN_PREFIXES
            || status
                .updated_at
                .is_none_or(|at| now_secs().saturating_sub(at) >= MAX_AGE_SECS)
    }

    /// The new list is checked before it replaces the current one.
    async fn update(&self, client: &reqwest::Client) -> Result<usize> {
        let mut resp = client.get(SOURCE).send().await?.error_for_status()?;
        let mut bytes = Vec::new();
        read_capped(&mut resp, MAX_BYTES, |chunk| {
            bytes.extend_from_slice(chunk);
            Ok(())
        })
        .await?;
        let table = tokio::task::block_in_place(|| VendorTable::checked(&bytes))?;
        let prefixes = table.len();
        atomic_write(&self.path, &bytes)
            .with_context(|| format!("writing {}", self.path.display()))?;
        *write(&self.table) = Arc::new(table);
        *write(&self.status) = VendorStatus {
            prefixes,
            updated_at: Some(now_secs()),
            error: None,
        };
        Ok(prefixes)
    }
}

/// Failures leave the current list in place; the vendors are a nicety, never a reason to stop.
pub async fn update_loop(state: Arc<AppState>) -> Result<()> {
    let vendors = &state.inventory.vendors;
    let client = reqwest::Client::builder()
        .timeout(DOWNLOAD_TIMEOUT)
        .https_only(true)
        .user_agent(USER_AGENT)
        .build()?;
    loop {
        let wait = if !vendors.is_due() {
            CHECK_INTERVAL
        } else {
            match vendors.update(&client).await {
                Ok(prefixes) => {
                    info!("device vendor list updated ({prefixes} prefixes)");
                    CHECK_INTERVAL
                }
                Err(e) => {
                    let error = format!("{e:#}");
                    warn!("device vendor list: {error}");
                    write(&vendors.status).error = Some(error);
                    RETRY_AFTER_FAILURE
                }
            }
        };
        tokio::time::sleep(wait).await;
    }
}

fn modified_secs(path: &Path) -> Option<u64> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    Some(modified.duration_since(UNIX_EPOCH).ok()?.as_secs())
}

/// `00:17:88<TAB>PhilipsLight<TAB>Philips Lighting BV`, or `00:55:DA:10/28<TAB>…` for smaller blocks.
fn parse_line(line: &str) -> Option<(u64, &str)> {
    if line.starts_with('#') {
        return None;
    }
    let mut columns = line.split('\t').map(str::trim);
    let prefix = columns.next()?;
    let short = columns.next()?;
    let name = columns.next().filter(|n| !n.is_empty()).unwrap_or(short);
    let (hex, bits) = match prefix.split_once('/') {
        Some((hex, bits)) => (hex, bits.parse().ok()?),
        None => (prefix, 24),
    };
    let mut value = 0u64;
    let mut len = 0;
    for byte in hex.split(':') {
        value = value << 8 | u64::from(u8::from_str_radix(byte, 16).ok()?);
        len += 1;
    }
    if !PREFIX_BITS.contains(&bits) || len > 6 || !is_plain(name) {
        return None;
    }
    Some((key(value << (8 * (6 - len)), bits), name))
}

/// Names end up in notifications and the UI, where control and bidi characters could hide or
/// reorder text.
fn is_plain(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME_LEN
        && !name.chars().any(|c| {
            c.is_control()
                || matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

/// Keeps only the first `bits` of a MAC address and tags them with their length.
fn key(mac: u64, bits: u8) -> u64 {
    u64::from(bits) << 48 | mac & !((1u64 << (48 - bits)) - 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn longest_registered_prefix_wins() {
        let table = VendorTable::parse(
            b"# comment\n\
             00:17:88         \tPhilipsLight\tPhilips Lighting BV\n\
             00:55:DA         \tIeeeRegi\tIEEE Registration Authority\n\
             00:55:DA:10/28   \tKoolPOS     \tKoolPOS Inc.\n\
             00:1B:C5:00:10/36\tOpenRBcomDir\tOpenRB.com, Direct SIA\n\
             00:00:01         \tXerox\n\
             00:00:02         \tEvil\tEvil\xe2\x80\xaeCorp\n",
        );
        let lookup = |mac: &str| table.lookup(mac.parse().unwrap());
        assert_eq!(lookup("00:17:88:12:34:56"), Some("Philips Lighting BV"));
        assert_eq!(lookup("00:55:da:1f:00:01"), Some("KoolPOS Inc."));
        assert_eq!(
            lookup("00:55:da:20:00:01"),
            Some("IEEE Registration Authority")
        );
        assert_eq!(lookup("00:1b:c5:00:1a:bc"), Some("OpenRB.com, Direct SIA"));
        assert_eq!(lookup("00:1b:c5:00:20:00"), None);
        assert_eq!(lookup("00:00:01:00:00:00"), Some("Xerox"));
        assert_eq!(lookup("00:00:02:00:00:00"), None);
        assert!(VendorTable::checked(b"<html>Not here</html>").is_err());
    }
}
