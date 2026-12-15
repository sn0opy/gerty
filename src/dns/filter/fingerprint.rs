//! 64-bit fingerprints of domain names, computed right to left so a single pass over a
//! query name yields the fingerprint of the name and of every parent domain.

const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const PRIME: u64 = 0x0000_0100_0000_01b3;
/// Names are at most 253 bytes, so they have at most 127 labels.
const MAX_LABELS: usize = 128;

fn step(hash: u64, byte: u8) -> u64 {
    (hash ^ u64::from(byte.to_ascii_lowercase())).wrapping_mul(PRIME)
}

/// SplitMix64's finaliser spreads FNV's output evenly over all 64 bits.
fn finish(mut hash: u64) -> u64 {
    hash = (hash ^ (hash >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    hash = (hash ^ (hash >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    hash ^ (hash >> 31)
}

/// Case-insensitive; the caller strips a trailing root dot.
pub fn of(name: &str) -> u64 {
    finish(name.bytes().rev().fold(OFFSET, step))
}

/// Fingerprints of a name and its parents, most specific first.
pub struct Suffixes {
    hashes: [u64; MAX_LABELS],
    len: usize,
}

impl Suffixes {
    pub fn of(name: &str) -> Self {
        let mut suffixes = Self {
            hashes: [0; MAX_LABELS],
            len: 0,
        };
        let mut hash = OFFSET;
        for byte in name.bytes().rev() {
            if byte == b'.' {
                suffixes.push(finish(hash));
            }
            hash = step(hash, byte);
        }
        if !name.is_empty() {
            suffixes.push(finish(hash));
        }
        suffixes
    }

    fn push(&mut self, hash: u64) {
        if self.len < MAX_LABELS {
            self.hashes[self.len] = hash;
            self.len += 1;
        }
    }

    /// Depth 0 is the name itself, depth 1 its parent, and so on.
    pub fn iter(&self) -> impl Iterator<Item = (usize, u64)> + '_ {
        self.hashes[..self.len].iter().rev().copied().enumerate()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suffixes_match_whole_name_fingerprints() {
        let got: Vec<u64> = Suffixes::of("A.b.example.com")
            .iter()
            .map(|(_, h)| h)
            .collect();
        let want: Vec<u64> = ["a.b.example.com", "b.example.com", "example.com", "com"]
            .iter()
            .map(|n| of(n))
            .collect();
        assert_eq!(got, want);
    }

    #[test]
    fn distinguishes_similar_names() {
        assert_ne!(of("ads.example.com"), of("adsexample.com"));
        assert_ne!(of("example.com"), of("com.example"));
    }
}
