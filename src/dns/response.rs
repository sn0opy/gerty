use hickory_proto::op::{Message, ResponseCode};

/// An empty answer to `req`, as the server for the local zone.
pub fn authoritative(req: &Message) -> Message {
    let mut resp = Message::response(req.metadata.id, req.metadata.op_code);
    resp.metadata.recursion_desired = req.metadata.recursion_desired;
    resp.metadata.authoritative = true;
    resp.queries = req.queries.clone();
    resp
}

pub fn error(req: &Message, code: ResponseCode) -> Message {
    let mut resp = authoritative(req);
    resp.metadata.authoritative = false;
    resp.metadata.response_code = code;
    resp
}

/// An empty answer from a resolver that recurses for this client.
pub fn recursive(req: &Message) -> Message {
    let mut resp = error(req, ResponseCode::NoError);
    resp.metadata.recursion_available = true;
    resp
}
