use std::sync::Arc;

#[cfg(test)]
use aide::axum::ApiRouter;
use axum::Router;

use crate::state::AppState;
use crate::web::{api, auth};

macro_rules! routes {
    ($serve:ident, $describe:ident; $($method:ident $path:literal => $handler:path, $id:literal, $summary:literal;)*) => {
        pub fn $serve() -> Router<Arc<AppState>> {
            Router::new()$(.route($path, axum::routing::$method($handler)))*
        }

        #[cfg(test)]
        fn $describe() -> ApiRouter<Arc<AppState>> {
            ApiRouter::new()$(.api_route_with($path, aide::axum::routing::$method($handler), |mut item| {
                let op = item.inner_mut().$method.as_mut().unwrap();
                op.operation_id = Some($id.into());
                op.summary = Some($summary.into());
                item
            }))*
        }
    };
}

routes! {
    sessions, session_docs;
    post "/api/login" => auth::login::login, "login", "Start a session";
    post "/api/logout" => auth::login::logout, "logout", "Clear the session cookie";
}

routes! {
    admin, admin_docs;
    get "/api/status" => api::status, "getStatus", "Get node, cluster, service and time status";
    get "/api/leases" => api::leases::list, "listLeases", "List active DHCP leases";
    delete "/api/leases/{ip}" => api::leases::release, "releaseLease", "Release a lease";
    post "/api/leases/{ip}/reserve" => api::leases::reserve, "reserveLease", "Turn a lease into a reservation";
    get "/api/devices" => api::devices::list, "listDevices", "List all known devices";
    delete "/api/devices/{mac}" => api::devices::remove, "removeDevice", "Forget an offline device until it gets another lease";
    get "/api/reservations" => api::reservations::list, "listReservations", "List DHCP reservations";
    put "/api/reservations" => api::reservations::upsert, "upsertReservation", "Create or replace a reservation by MAC address";
    delete "/api/reservations/{mac}" => api::reservations::remove, "removeReservation", "Delete a reservation";
    get "/api/settings" => api::settings::show, "getSettings", "Get shared DHCP, DNS, NTP and metrics settings";
    put "/api/settings" => api::settings::replace, "replaceSettings", "Replace shared settings at the supplied revision";
    get "/api/dhcp/servers" => api::dhcp::servers, "previewServers", "Preview DNS and NTP servers offered to a subnet";
    get "/api/node" => api::node::show, "getNode", "Get this node's local settings";
    put "/api/node" => api::node::replace, "replaceNode", "Replace this node's local settings";
    post "/api/node/pin" => api::node::pin, "pinPeer", "Add a discovered peer to this node's configured peers";
    get "/api/dns/stats" => api::dns::stats, "getDnsStats", "Get DNS counters, rankings, upstream and cache statistics";
    get "/api/dns/check" => api::dns::check, "checkDns", "Explain filtering and rewrites for a domain, ignoring the local DHCP zone";
    get "/api/filtering" => api::filtering::show, "getFiltering", "Get DNS filter settings";
    put "/api/filtering" => api::filtering::replace, "replaceFiltering", "Replace filter settings at the supplied revision";
    get "/api/filtering/status" => api::filtering::status, "getFilterStatus", "Get protection state and per-list rule counts";
    post "/api/filtering/protection" => api::filtering::protect, "setProtection", "Resume, pause or disable DNS blocking";
    post "/api/filtering/refresh" => api::filtering::refresh, "refreshFilters", "Request a refresh of all filter lists";
    get "/api/notifications" => api::notifications::show, "getNotifications", "Get notification events and services";
    put "/api/notifications" => api::notifications::replace, "replaceNotifications", "Replace notification settings at the supplied revision";
    post "/api/notifications/test" => api::notifications::test, "testNotifications", "Send a test with the supplied settings without saving them";
    get "/api/config" => api::config::show, "getConfig", "Read shared TOML with the admin password and metrics token cleared";
    put "/api/config" => api::config::replace, "replaceConfig", "Replace shared TOML without checking the revision; empty password and metrics token preserve existing values";
}

#[cfg(test)]
pub fn docs() -> ApiRouter<Arc<AppState>> {
    admin_docs().merge(session_docs())
}
