use std::borrow::Cow;
use std::fmt;
use std::str::FromStr;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct MacAddr(pub [u8; 6]);

impl JsonSchema for MacAddr {
    fn schema_name() -> Cow<'static, str> {
        "MacAddr".into()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let pattern = if generator.contract().is_serialize() {
            "^([0-9a-f]{2}:){5}[0-9a-f]{2}$"
        } else {
            "^([:.\\-]*[0-9a-fA-F]){12}[:.\\-]*$"
        };
        json_schema!({"type": "string", "pattern": pattern, "examples": ["aa:bb:cc:dd:ee:ff"]})
    }
}

impl MacAddr {
    pub fn from_slice(bytes: &[u8]) -> Option<Self> {
        bytes.get(..6)?.try_into().ok().map(MacAddr)
    }

    /// Set by phones and laptops that make up a private address per network.
    pub fn is_local(self) -> bool {
        self.0[0] & 0x02 != 0
    }

    pub fn to_u64(self) -> u64 {
        self.0.iter().fold(0, |acc, b| acc << 8 | u64::from(*b))
    }
}

impl FromStr for MacAddr {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let hex: String = s
            .chars()
            .filter(|c| !matches!(c, ':' | '-' | '.'))
            .collect();
        let bytes = hex::decode(&hex).map_err(|_| format!("invalid MAC address '{s}'"))?;
        Self::from_slice(&bytes)
            .filter(|_| bytes.len() == 6)
            .ok_or_else(|| format!("invalid MAC address '{s}'"))
    }
}

impl fmt::Display for MacAddr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [a, b, c, d, e, g] = self.0;
        write!(f, "{a:02x}:{b:02x}:{c:02x}:{d:02x}:{e:02x}:{g:02x}")
    }
}

impl fmt::Debug for MacAddr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl Serialize for MacAddr {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for MacAddr {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_common_formats() {
        let expected = MacAddr([0xaa, 0xbb, 0xcc, 0x00, 0x11, 0x22]);
        assert_eq!("AA:BB:CC:00:11:22".parse::<MacAddr>().unwrap(), expected);
        assert_eq!("aa-bb-cc-00-11-22".parse::<MacAddr>().unwrap(), expected);
        assert_eq!("aabbcc001122".parse::<MacAddr>().unwrap(), expected);
        assert_eq!(expected.to_string(), "aa:bb:cc:00:11:22");
        assert!("aa:bb".parse::<MacAddr>().is_err());
        assert!("aa:bb:cc:00:11:22:33".parse::<MacAddr>().is_err());
    }
}
