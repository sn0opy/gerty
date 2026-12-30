# API

The web UI uses the API at `https://<node>:8067/api/`, which scripts can use too. Changes to leases, devices, reservations and settings reach the other nodes like edits in the UI.

The [OpenAPI 3.1 specification](openapi.json) lists the operations, parameters, request and response types, and errors. Use `https://<node>:8067` as the base URL; paths already include `/api`. Bodies are JSON unless specified otherwise.

## Authentication

Use HTTP Basic auth with the `[admin]` login, or the `gerty_session` cookie from `POST /api/login` with `{"user": …, "password": …}`. Login and logout (`POST /api/logout`) return `204` and set or clear the cookie.

```sh
curl -k -u admin:… https://dhcp1.lan:8067/api/leases
```

`-k` accepts the generated certificate. After 5 failed logins a client is locked out, for up to 5 minutes; IPv6 clients by their /64.

Browsers may only send changes from gerty's own pages. Tools like curl send no `Origin` header and aren't affected.

## Errors

Errors normally have a plain-text body. `400` indicates an invalid request or rejected edit, `404` a missing lease or device. Missing or incorrect credentials return `401`, cross-site changes `403`, and lockouts `429` with `Retry-After` in seconds. If password verification is busy, `503` has no body. Body extractors can also reject oversized requests (`413`), non-JSON content types on JSON endpoints (`415`) and JSON with incorrect field types or missing required fields (`422`).

## Revisions

Changes to the shared config answer `{"revision": n}`. `/api/settings`, `/api/filtering` and `/api/notifications` include the `revision` they were read at; send it back with the `PUT`. If the config changed in the meantime, the `PUT` fails instead of overwriting that change.

```sh
curl -k -u admin:… https://dhcp1.lan:8067/api/settings > settings.json
# edit settings.json
curl -k -u admin:… -X PUT -H 'Content-Type: application/json' \
  --data @settings.json https://dhcp1.lan:8067/api/settings
```

`GET /api/config` and `PUT /api/config` use the whole shared configuration as TOML (`text/plain`), without a revision check. The password and metrics token come out empty and stay unchanged if left empty. `PUT` returns a JSON revision.

## Endpoints

| Method | Path | |
|---|---|---|
| POST | `/api/login`, `/api/logout` | session cookie |
| GET | `/api/status` | node, HA, peers, NTP, problems; `services` of this node and each peer: where they serve DNS and NTP |
| GET | `/api/leases` | active leases; `?all=true` adds expired, released and declined ones |
| DELETE | `/api/leases/{ip}` | release a lease |
| POST | `/api/leases/{ip}/reserve` | turn a lease into a reservation |
| GET/PUT | `/api/reservations` | list / upsert by MAC |
| DELETE | `/api/reservations/{mac}` | delete a reservation |
| GET | `/api/devices` | every device that ever held a lease and wasn't removed |
| DELETE | `/api/devices/{mac}` | remove an offline device; it is listed again, as new, once it gets another lease |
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
