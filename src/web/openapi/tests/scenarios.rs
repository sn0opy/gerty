use axum::Router;
use axum::http::header::AUTHORIZATION;
use serde_json::{Value, json};

use super::client::Client;

pub async fn login(client: &mut Client) {
    client.call("GET", "/api/status", None, 401).await;
    client
        .headers
        .insert(AUTHORIZATION, "Basic YWRtaW46dGVzdA==".parse().unwrap());
    client.get("/api/status").await;
    client.headers.clear();
    client
        .headers
        .insert("sec-fetch-site", "cross-site".parse().unwrap());
    client.call("POST", "/api/login", None, 403).await;
    client.headers.clear();
    client.call("POST", "/api/login", None, 415).await;
    client
        .call("POST", "/api/login", Some(json!({})), 422)
        .await;
    client
        .call(
            "POST",
            "/api/login",
            Some(json!({"user":"admin","password":"test"})),
            204,
        )
        .await;
}

pub async fn reads(client: &mut Client) {
    for path in [
        "/api/status",
        "/api/leases?all=true",
        "/api/devices",
        "/api/reservations",
        "/api/dhcp/servers?cidr=192.168.1.0%2F24",
        "/api/filtering/status",
        "/api/dns/stats",
    ] {
        client.get(path).await;
    }
    for (name, result) in [
        ("rewrite", "rewritten"),
        ("allowed", "allowed"),
        ("blocked", "blocked"),
        ("other", "unlisted"),
    ] {
        let check = client
            .get(&format!("/api/dns/check?name={name}.test"))
            .await;
        assert_eq!(check["result"], result);
    }
    client.call("GET", "/api/dns/check", None, 400).await;
}

pub async fn leases_and_reservations(client: &mut Client) {
    client
        .call("DELETE", "/api/leases/192.168.1.121", None, 404)
        .await;
    client
        .call("POST", "/api/leases/192.168.1.120/reserve", None, 200)
        .await;
    client
        .call("DELETE", "/api/leases/192.168.1.120", None, 200)
        .await;
    client
        .call("DELETE", "/api/devices/02:00:00:00:00:01", None, 200)
        .await;
    client
        .call(
            "PUT",
            "/api/reservations",
            Some(json!({"ip":"192.168.1.20","mac":"02-00-00-00-00-01"})),
            200,
        )
        .await;
    client
        .call("DELETE", "/api/reservations/020000000001", None, 200)
        .await;
}

pub async fn settings(client: &mut Client) {
    let mut settings = client.get("/api/settings").await;
    settings["metrics"]["token"] = json!("test-metrics-token");
    settings["subnets"][0]["dns_servers"] = json!(["192.168.1.2"]);
    client
        .call("PUT", "/api/settings", Some(settings.clone()), 200)
        .await;
    client
        .call("PUT", "/api/settings", Some(settings), 400)
        .await;
    let settings = client.get("/api/settings").await;
    assert!(settings["metrics"].get("token").is_none());
    assert_eq!(settings["metrics"]["token_set"], true);
}

pub async fn unchanged_config(client: &mut Client) {
    for path in ["/api/config", "/api/filtering", "/api/notifications"] {
        let body = client.get(path).await;
        client.call("PUT", path, Some(body), 200).await;
    }
}

pub async fn notifications(client: &mut Client) {
    let body = client.get("/api/notifications").await;
    client
        .call("POST", "/api/notifications/test", Some(body.clone()), 400)
        .await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let ntfy = Router::new().route("/", axum::routing::post(|| async {}));
    let task = tokio::spawn(async move { axum::serve(listener, ntfy).await.unwrap() });
    let mut test = body;
    test["ntfy"] = json!({"enabled":true, "server":url, "topic":"test"});
    let results = client
        .call("POST", "/api/notifications/test", Some(test), 200)
        .await;
    task.abort();
    assert_eq!(results[0]["error"], Value::Null);
}

pub async fn filtering(client: &mut Client) {
    client
        .call(
            "POST",
            "/api/filtering/protection",
            Some(json!({"enabled":false,"pause_secs":60})),
            200,
        )
        .await;
    client
        .call("POST", "/api/filtering/refresh", None, 200)
        .await;
}

pub async fn node(client: &mut Client) {
    let mut node = client.get("/api/node").await;
    for field in [
        "name",
        "available",
        "dhcp_listening_on",
        "env_peers",
        "generated_cert",
        "state_dir",
        "peer_secret",
    ] {
        node.as_object_mut().unwrap().remove(field);
    }
    client.call("PUT", "/api/node", Some(node), 200).await;
    client
        .call(
            "POST",
            "/api/node/pin",
            Some(json!({"url":"https://192.0.2.2:8067"})),
            200,
        )
        .await;
}

pub async fn logout_and_lockout(client: &mut Client) {
    client.call("POST", "/api/logout", None, 204).await;
    client.call("GET", "/api/status", None, 401).await;
    for status in [401, 401, 401, 401, 401, 429] {
        client
            .call(
                "POST",
                "/api/login",
                Some(json!({"user":"admin","password":"wrong"})),
                status,
            )
            .await;
    }
}
