use anyhow::{Result, bail};
use hickory_proto::op::{Message, MessageType, ResponseCode};

pub fn check_response(bytes: &[u8], query: &Message) -> Result<Message> {
    let resp = Message::from_vec(bytes)?;
    if resp.metadata.message_type != MessageType::Response
        || resp.metadata.id != query.metadata.id
        || resp.queries != query.queries
    {
        bail!("response does not match the query");
    }
    Ok(resp)
}

pub fn is_truncated(resp: &[u8]) -> bool {
    resp.get(2).is_some_and(|flags| flags & 0x02 != 0)
}

pub fn same_id(response: &[u8], query: &[u8]) -> bool {
    response.len() >= 2 && query.len() >= 2 && response[..2] == query[..2]
}

/// SERVFAIL and REFUSED are kept in case nobody does better.
pub fn is_final(resp: &Message) -> bool {
    !matches!(
        resp.metadata.response_code,
        ResponseCode::ServFail | ResponseCode::Refused
    )
}
