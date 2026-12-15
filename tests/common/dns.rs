use std::net::{IpAddr, Ipv4Addr};

use gerty::dns::{Transport, resolve};
use gerty::state::AppState;
use hickory_proto::op::{Message, Query};
use hickory_proto::rr::{Name, RData, RecordType};

const QUERY_ID: u16 = 4321;

/// Runs a recursive query through the resolver, as the UDP server would.
pub async fn ask_from(state: &AppState, client: IpAddr, name: &str, qtype: RecordType) -> Message {
    ask_name_from(state, client, Name::from_ascii(name).unwrap(), qtype).await
}

pub async fn ask_name_from(
    state: &AppState,
    client: IpAddr,
    name: Name,
    qtype: RecordType,
) -> Message {
    let mut query = Message::query();
    query.metadata.id = QUERY_ID;
    query.metadata.recursion_desired = true;
    query.add_query(Query::query(name, qtype));
    let bytes = resolve(state, &query.to_vec().unwrap(), client, Transport::Udp)
        .await
        .unwrap();
    let resp = Message::from_vec(&bytes).unwrap();
    assert_eq!(resp.metadata.id, QUERY_ID);
    resp
}

pub fn first_a(resp: &Message) -> Option<Ipv4Addr> {
    resp.answers.iter().find_map(|r| match &r.data {
        RData::A(a) => Some(a.0),
        _ => None,
    })
}
