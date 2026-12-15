use dhcproto::v4::{DhcpOption, HType, Message, OptionCode};

use crate::leases::Lease;
use crate::mac::MacAddr;
use crate::util::sanitize_hostname;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ClientKey {
    Id(String),
    Mac(MacAddr),
}

#[derive(Clone, Debug)]
pub struct Client {
    pub mac: MacAddr,
    pub client_id: Option<String>,
    pub hostname: Option<String>,
    key: ClientKey,
}

impl Client {
    pub fn from_request(req: &Message) -> Option<Self> {
        if req.htype() != HType::Eth || req.hlen() != 6 {
            return None;
        }
        let mac = MacAddr::from_slice(req.chaddr())?;
        let client_id = client_id(req);
        let key = match &client_id {
            Some(id) => ClientKey::Id(id.clone()),
            None => ClientKey::Mac(mac),
        };
        Some(Self {
            mac,
            client_id,
            hostname: hostname(req),
            key,
        })
    }

    pub fn key(&self) -> &ClientKey {
        &self.key
    }

    pub fn owns(&self, lease: &Lease) -> bool {
        lease.belongs_to(self.mac, self.client_id.as_deref())
    }
}

fn client_id(req: &Message) -> Option<String> {
    match req.opts().get(OptionCode::ClientIdentifier) {
        Some(DhcpOption::ClientIdentifier(id)) if !id.is_empty() => Some(hex::encode(id)),
        _ => None,
    }
}

fn hostname(req: &Message) -> Option<String> {
    match req.opts().get(OptionCode::Hostname) {
        Some(DhcpOption::Hostname(name)) => sanitize_hostname(name),
        _ => fqdn_hostname(req),
    }
}

fn fqdn_hostname(req: &Message) -> Option<String> {
    let Some(DhcpOption::ClientFQDN(fqdn)) = req.opts().get(OptionCode::ClientFQDN) else {
        return None;
    };
    let first_label = fqdn.domain().iter().next()?;
    sanitize_hostname(&String::from_utf8_lossy(first_label))
}
