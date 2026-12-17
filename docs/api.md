# API

The web UI uses a JSON API at `https://<node>:8067/api/`, which scripts can use too. Changes to leases, reservations and settings reach the other nodes like edits in the UI.

## Authentication

HTTP basic auth with the `[admin]` login, or the cookie from `POST /api/login` with `{"user": …, "password": …}`:

```sh
curl -k -u admin:… https://dhcp1.lan:8067/api/leases
```

`-k` accepts the generated certificate. After 5 failed logins a client is locked out, for up to 5 minutes; IPv6 clients by their /64.

Browsers may only send changes from gerty's own pages. Tools like curl send no `Origin` header and aren't affected.

## Errors

Failed requests get `400` or `404` with a plain-text message.

## Revisions

Changes to the shared config answer `{"revision": n}`. `/api/settings`, `/api/filtering` and `/api/notifications` include the `revision` they were read at; send it back with the `PUT`. If the config changed in the meantime, the `PUT` fails instead of overwriting that change.

```sh
curl -k -u admin:… https://dhcp1.lan:8067/api/settings > settings.json
# edit settings.json
curl -k -u admin:… -X PUT -H 'Content-Type: application/json' \
  --data @settings.json https://dhcp1.lan:8067/api/settings
```

## Endpoints

| Method | Path | |
|---|---|---|
| POST | `/api/login`, `/api/logout` | session cookie |
| GET | `/api/status` | node, HA, peers, NTP, problems; `services` of this node and each peer: where they serve DNS and NTP |
| GET | `/api/leases` | active leases; `?all=true` adds expired and released ones |
| DELETE | `/api/leases/{ip}` | release a lease |
| POST | `/api/leases/{ip}/reserve` | turn a lease into a reservation |
| GET/PUT | `/api/reservations` | list / upsert by MAC |
| DELETE | `/api/reservations/{mac}` | delete a reservation |
| GET | `/api/devices` | every device that ever held a lease |
| GET/PUT | `/api/settings` | shared config without reservations, filtering and notifications |
| GET/PUT | `/api/config` | the whole shared config as TOML, without a revision check; password and metrics token come out empty, and stay unchanged if left empty |
| GET | `/api/dhcp/servers?cidr=` | the DNS and NTP servers clients in a subnet get: the answering node, and every node's addresses with why each is or isn't offered in `"cluster"` mode |
| GET/PUT | `/api/node` | this node's settings (not synced) |
| POST | `/api/node/pin` | `{"url": …}`: keep a discovered peer in `peers` |
| GET/PUT | `/api/notifications` | events and services |
| POST | `/api/notifications/test` | send a test notification with the given settings |
| GET/PUT | `/api/filtering` | lists, allow/blocklist, rewrites, blocking mode |
| GET | `/api/filtering/status` | protection state, rules per list |
| POST | `/api/filtering/protection` | `{"enabled": true}` resumes; `{"enabled": false, "pause_secs": n}` pauses; `{"enabled": false}` turns blocking off |
| POST | `/api/filtering/refresh` | download all lists now |
| GET | `/api/dns/stats` | counters, top lists, upstreams, cache |
| GET | `/api/dns/check?name=` | why a name is blocked, allowed or rewritten |

`/metrics` and `/api/peer/*` aren't part of this API: see Metrics in the README, and [high-availability.md](high-availability.md) for the peer requests.

## Example: reserve an address

```sh
curl -k -u admin:… -X PUT -H 'Content-Type: application/json' \
  -d '{"mac": "aa:bb:cc:dd:ee:ff", "ip": "192.168.1.20", "hostname": "printer"}' \
  https://dhcp1.lan:8067/api/reservations
```
