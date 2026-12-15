use std::time::{SystemTime, UNIX_EPOCH};

const NTP_UNIX_OFFSET: i128 = 2_208_988_800;
const NANOS: i128 = 1_000_000_000;
const ERA: i128 = 1 << 32;

pub const MODE_CLIENT: u8 = 3;
pub const MODE_SERVER: u8 = 4;
pub const PACKET_LEN: usize = 48;

pub fn system_unix_nanos() -> i128 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_nanos() as i128,
        Err(e) => -(e.duration().as_nanos() as i128),
    }
}

/// 64-bit NTP timestamp: 32 bits seconds since 1900, 32 bits fraction.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Timestamp(pub u64);

impl Timestamp {
    pub fn from_unix_nanos(nanos: i128) -> Self {
        let ntp_nanos = nanos + NTP_UNIX_OFFSET * NANOS;
        let secs = ntp_nanos.div_euclid(NANOS).rem_euclid(ERA) as u64;
        let frac = ((ntp_nanos.rem_euclid(NANOS) << 32) / NANOS) as u64;
        Self((secs << 32) | frac)
    }

    /// Assumes the timestamp lies within ±68 years of `reference` (handles era rollover).
    pub fn to_unix_nanos(self, reference: i128) -> i128 {
        let secs = i128::from(self.0 >> 32);
        let frac = i128::from(self.0 & 0xffff_ffff);
        let ref_secs = reference.div_euclid(NANOS) + NTP_UNIX_OFFSET;
        let era = (ref_secs - secs + ERA / 2).div_euclid(ERA);
        let ntp_secs = secs + era * ERA;
        (ntp_secs - NTP_UNIX_OFFSET) * NANOS + ((frac * NANOS) >> 32)
    }
}

/// NTP "short format": 16.16 fixed point seconds.
pub fn short_from_secs(secs: f64) -> u32 {
    (secs.clamp(0.0, 65_535.0) * 65_536.0) as u32
}

pub fn short_to_secs(value: u32) -> f64 {
    f64::from(value) / 65_536.0
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Packet {
    pub leap: u8,
    pub version: u8,
    pub mode: u8,
    pub stratum: u8,
    pub poll: i8,
    pub precision: i8,
    pub root_delay: u32,
    pub root_dispersion: u32,
    pub ref_id: [u8; 4],
    pub ref_ts: Timestamp,
    pub origin_ts: Timestamp,
    pub receive_ts: Timestamp,
    pub transmit_ts: Timestamp,
}

impl Packet {
    pub fn decode(buf: &[u8]) -> Option<Self> {
        let b: &[u8; PACKET_LEN] = buf.get(..PACKET_LEN)?.try_into().ok()?;
        let u32_at = |i: usize| u32::from_be_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        let ts_at = |i: usize| Timestamp((u64::from(u32_at(i)) << 32) | u64::from(u32_at(i + 4)));
        Some(Self {
            leap: b[0] >> 6,
            version: (b[0] >> 3) & 0x7,
            mode: b[0] & 0x7,
            stratum: b[1],
            poll: b[2] as i8,
            precision: b[3] as i8,
            root_delay: u32_at(4),
            root_dispersion: u32_at(8),
            ref_id: [b[12], b[13], b[14], b[15]],
            ref_ts: ts_at(16),
            origin_ts: ts_at(24),
            receive_ts: ts_at(32),
            transmit_ts: ts_at(40),
        })
    }

    pub fn encode(&self) -> [u8; PACKET_LEN] {
        let mut b = [0u8; PACKET_LEN];
        b[0] = (self.leap << 6) | ((self.version & 0x7) << 3) | (self.mode & 0x7);
        b[1] = self.stratum;
        b[2] = self.poll as u8;
        b[3] = self.precision as u8;
        b[4..8].copy_from_slice(&self.root_delay.to_be_bytes());
        b[8..12].copy_from_slice(&self.root_dispersion.to_be_bytes());
        b[12..16].copy_from_slice(&self.ref_id);
        b[16..24].copy_from_slice(&self.ref_ts.0.to_be_bytes());
        b[24..32].copy_from_slice(&self.origin_ts.0.to_be_bytes());
        b[32..40].copy_from_slice(&self.receive_ts.0.to_be_bytes());
        b[40..48].copy_from_slice(&self.transmit_ts.0.to_be_bytes());
        b
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamp_roundtrip() {
        let now = system_unix_nanos();
        let back = Timestamp::from_unix_nanos(now).to_unix_nanos(now);
        assert!((back - now).abs() < 2);
        // Past the 2036 era rollover.
        let later = 2_200_000_000 * NANOS + 123;
        let back = Timestamp::from_unix_nanos(later).to_unix_nanos(later);
        assert!((back - later).abs() < 2);
    }

    #[test]
    fn packet_roundtrip() {
        let p = Packet {
            leap: 0,
            version: 4,
            mode: MODE_SERVER,
            stratum: 2,
            poll: 6,
            precision: -20,
            root_delay: short_from_secs(0.25),
            root_dispersion: 42,
            ref_id: [1, 2, 3, 4],
            ref_ts: Timestamp(1),
            origin_ts: Timestamp(2),
            receive_ts: Timestamp(3),
            transmit_ts: Timestamp(u64::MAX),
        };
        assert_eq!(Packet::decode(&p.encode()), Some(p));
        assert_eq!(short_to_secs(short_from_secs(0.25)), 0.25);
    }
}
