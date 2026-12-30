use std::net::Ipv4Addr;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Query, State};
use ipnet::Ipv4Net;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::dhcp::{Candidate, Cluster, Service};
use crate::state::AppState;

#[derive(Deserialize, JsonSchema)]
pub struct ServersQuery {
    #[schemars(schema_with = "crate::config::cidr_schema")]
    cidr: Ipv4Net,
}

#[derive(Serialize, JsonSchema)]
pub struct ServersPreview {
    answering: String,
    dns: ServicePreview,
    ntp: ServicePreview,
}

#[derive(Serialize, JsonSchema)]
struct ServicePreview {
    answering_serves: bool,
    /// `null` for relayed subnets.
    answering_addr: Option<Ipv4Addr>,
    cluster: Vec<Candidate>,
}

impl ServicePreview {
    fn of(cluster: &Cluster, service: Service, cidr: Ipv4Net) -> Self {
        Self {
            answering_serves: cluster.answering_serves(service),
            answering_addr: cluster.answering_addr(service, cidr),
            cluster: cluster.candidates(service, cidr),
        }
    }
}

pub async fn servers(
    State(state): State<Arc<AppState>>,
    Query(query): Query<ServersQuery>,
) -> Json<ServersPreview> {
    let config = state.config();
    let cluster = Cluster::answered_now(&config.node, &state.ha);
    Json(ServersPreview {
        answering: cluster.answering().name.clone(),
        dns: ServicePreview::of(&cluster, Service::Dns, query.cidr),
        ntp: ServicePreview::of(&cluster, Service::Ntp, query.cidr),
    })
}
