use std::fmt;
use std::net::Ipv4Addr;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::de::value::SeqAccessDeserializer;
use serde::de::{self, SeqAccess, Unexpected, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

const CLUSTER: &str = "cluster";

#[derive(Clone, Debug, PartialEq, Eq, JsonSchema)]
#[schemars(untagged)]
pub enum Servers {
    /// In this order; none means the answering node itself.
    Listed(Vec<Ipv4Addr>),
    /// Every node that serves it in the subnet, as the answering node sees the cluster.
    #[schemars(schema_with = "cluster_schema")]
    Cluster,
}

fn cluster_schema(_: &mut SchemaGenerator) -> Schema {
    json_schema!({"type": "string", "const": CLUSTER})
}

impl Default for Servers {
    fn default() -> Self {
        Self::Listed(Vec::new())
    }
}

impl Serialize for Servers {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Listed(ips) => ips.serialize(serializer),
            Self::Cluster => serializer.serialize_str(CLUSTER),
        }
    }
}

impl<'de> Deserialize<'de> for Servers {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(ServersVisitor)
    }
}

struct ServersVisitor;

impl<'de> Visitor<'de> for ServersVisitor {
    type Value = Servers;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "a list of IPv4 addresses or \"{CLUSTER}\"")
    }

    fn visit_str<E: de::Error>(self, value: &str) -> Result<Servers, E> {
        if value == CLUSTER {
            Ok(Servers::Cluster)
        } else {
            Err(E::invalid_value(Unexpected::Str(value), &self))
        }
    }

    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Servers, A::Error> {
        Vec::deserialize(SeqAccessDeserializer::new(seq)).map(Servers::Listed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Subnet {
        servers: Servers,
    }

    fn parse(text: &str) -> Result<Servers, toml::de::Error> {
        toml::from_str::<Subnet>(text).map(|s| s.servers)
    }

    #[test]
    fn lists_and_cluster_round_trip() {
        for servers in [
            Servers::Cluster,
            Servers::default(),
            Servers::Listed(vec![Ipv4Addr::new(192, 168, 1, 2)]),
        ] {
            let text = toml::to_string(&Subnet {
                servers: servers.clone(),
            })
            .unwrap();
            assert_eq!(parse(&text).unwrap(), servers);
            let json = serde_json::to_string(&servers).unwrap();
            assert_eq!(serde_json::from_str::<Servers>(&json).unwrap(), servers);
        }
    }

    #[test]
    fn other_words_and_addresses_are_refused() {
        assert!(parse(r#"servers = "all""#).is_err());
        assert!(parse(r#"servers = ["fd00::1"]"#).is_err());
        assert!(parse("servers = 3").is_err());
    }
}
