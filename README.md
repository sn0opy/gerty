# gerty

DHCP, DNS and NTP for a local network in one Rust binary with a web UI. It runs on one machine, or on several that fail over in hot standby.

- **DHCPv4**: pools, reservations, relays (giaddr), DECLINE/RELEASE/INFORM
- **DNS**: A/PTR records for leases and reservations; everything else forwarded over UDP, TCP, DoT or DoH and cached, with a choice of how upstreams are picked
- **DNS filtering**: adblock and hosts lists, allow/blocklist, wildcard rewrites, cluster-wide pause, 24 h statistics
- **NTP**: serves time corrected against upstream servers and pools
- **Devices**: every device that ever got an address, with its vendor
- **Notifications** through ntfy and Pushover: new devices, failover, unreachable peers, full pools, address conflicts, blocked logins
- **Prometheus metrics** for DHCP, DNS, NTP and the cluster
- **High availability**: leases and config replicated between nodes, which find each other on the LAN
- **Web UI** for all of it

No database, no other services: one TOML file plus a lease journal.

## Setup

Start from `gerty --example-config` and set `[admin] password` (hashed on startup) and the subnets. `gerty --check -c <file>` validates a config.

- DHCP listens on every interface with an address in a configured subnet; `[node] interfaces` restricts that
- `systemd-resolved` holds `127.0.0.53:53`: set `dns_listen` to concrete addresses or disable its stub listener. `chronyd`/`ntpd` must not use port 123

## Running

### Directly

```sh
cargo build --release
sudo install -m755 target/release/gerty /usr/local/bin/
sudo mkdir -p /etc/gerty
gerty --example-config | sudo tee /etc/gerty/config.toml   # then edit it
sudo gerty
```

This runs gerty in the foreground as root, with the config in `/etc/gerty/config.toml` and state in `/var/lib/gerty`.

### systemd

After the binary and config are in place as above, run it as its own user:

```sh
sudo useradd --system --home /var/lib/gerty gerty
sudo install -d -o gerty -g gerty -m700 /etc/gerty /var/lib/gerty
sudo chown gerty:gerty /etc/gerty/config.toml
sudo install -m644 contrib/gerty.service /etc/systemd/system/
sudo systemctl enable --now gerty
```

### Docker

```sh
docker build --pull --no-cache-filter certs -t gerty .
sudo mkdir -p /srv/gerty/etc /srv/gerty/state
docker run --rm gerty --example-config | sudo tee /srv/gerty/etc/config.toml   # then edit it
docker run -d \
  --name gerty \
  --restart unless-stopped \
  --network host \
  --cap-drop ALL \
  --cap-add NET_BIND_SERVICE \
  --cap-add NET_RAW \
  -v /srv/gerty/etc:/etc/gerty \
  -v /srv/gerty/state:/var/lib/gerty \
  gerty
```

Host networking is needed for DHCP. Mount directories, not the config file: gerty replaces it atomically.

Files, backups, upgrades and moving the primary: see [docs/operations.md](docs/operations.md).

## Web UI / API

`https://<node>:8067/`, log in with the `[admin]` login.

| DNS | Filters |
|---|---|
| ![DNS](docs/screenshots/dns.png) | ![Filters](docs/screenshots/filters.png) |
| **Leases** | **Reservations** |
| ![Leases](docs/screenshots/leases.png) | ![Reservations](docs/screenshots/reservations.png) |
| **Devices** | **Notifications** |
| ![Devices](docs/screenshots/devices.png) | ![Notifications](docs/screenshots/notifications.png) |
| **Cluster** | **Time** |
| ![Cluster](docs/screenshots/cluster.png) | ![Time](docs/screenshots/time.png) |

Scripts can use the UI's JSON API with the same login, see [docs/api.md](docs/api.md) and the [OpenAPI spec](docs/openapi.json). To change it, see [docs/development.md](docs/development.md).

## Upstreams and cache

| `[dns] upstreams` | Protocol |
|---|---|
| `9.9.9.9`, `[2620:fe::fe]:53` | UDP, TCP when truncated |
| `tcp://9.9.9.9` | TCP |
| `tls://dns.quad9.net` | DNS-over-TLS |
| `https://cloudflare-dns.com/dns-query` | DNS-over-HTTPS (HTTP/2) |

- Only private networks and the DHCP subnets get answers
- `upstream_strategy` picks who answers: `fastest` (default), `round_robin`, `in_order` (the first that works) or `parallel` (all at once, first answer wins). Upstreams that just failed are asked last
- Upstream hostnames are resolved via `bootstrap` (Quad9 by default)
- `[[dns.forwards]]` sends a domain and its subdomains to their own upstreams, e.g. `domain = "fritz.box"`, `upstreams = ["192.168.178.1"]`. Reverse zones work too
- `cache_size_mib` (default 4, 0 disables) caches answers for their TTL

## DNS filtering

- Precedence: rewrites > allowlist > blocklist > list exceptions (`@@`) > list blocks
- `example.com` covers its subdomains, `*.example.com` only the subdomains
- Supported syntax: hosts files, domain lists, `||x^`, `|x^`, `.x^`, `@@`, `$badfilter`. `$important` counts as a plain rule; other rules are skipped
- Blocked names get `0.0.0.0`/`::` or NXDOMAIN

## HTTPS

The web port serves TLS 1.3 only, with the post-quantum X25519MLKEM768 key exchange where the client supports it, and redirects plain HTTP. Each node generates a certificate in `state_dir`, which browsers warn about, unless it has its own:

```toml
[node]
tls_cert = "/etc/gerty/fullchain.pem"
tls_key = "/etc/gerty/privkey.pem"
```

New paths take a restart; renewed files, e.g. from certbot, are picked up within a minute.

## Metrics

Off by default. Turn it on under Settings → Prometheus metrics, which also generates a token:

```yaml
scrape_configs:
  - job_name: gerty
    scheme: https
    tls_config: { insecure_skip_verify: true }   # or ca_file for your own certificates
    authorization: { credentials: "<token>" }
    static_configs:
      - targets: ["dhcp1.lan:8067", "dhcp2.lan:8067"]
```

## High availability

Several nodes can share leases and config: one serves DHCP, the others stand by. Give every node the same peer secret in `GERTY_PEER_SECRET`; new nodes need no config file and find the others on the LAN. See [docs/high-availability.md](docs/high-availability.md).

## Limitations

- Linux only
- DHCPv4 only
- No DNS-over-QUIC, no DNSSEC validation, no regex list rules

## License

MIT, see [LICENSE](LICENSE).
