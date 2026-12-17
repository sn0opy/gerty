# High availability

Several nodes share leases and config. One serves DHCP, the others stand by. DNS and NTP run on every node, so set `dns_servers`/`ntp_servers` to `"cluster"`: clients then get every node that serves them in their subnet, as the node answering DHCP sees the cluster, and pick up changes when they renew.

```
       primary (dhcp1)                       standby (dhcp2)
  ┌───────────────────────┐   heartbeat   ┌───────────────────────┐
  │ DHCP  (serving)       │◄────────────► │ DHCP  (idle)          │
  │ DNS / NTP (always on) │  lease push   │ DNS / NTP (always on) │
  │ config.toml           │ ────────────► │ config.toml           │
  │ leases.jsonl          │  config sync  │ leases.jsonl          │
  └───────────────────────┘ ◄───────────► └───────────────────────┘
```

## Adding nodes

Every node needs the same peer secret, in `GERTY_PEER_SECRET` (preferred, as it never ends up in the config file) or in `[node] peer_secret`. For systemd, `sudo systemctl edit gerty` and add `[Service] Environment=GERTY_PEER_SECRET=...`; for Docker, `-e GERTY_PEER_SECRET=...`.

New nodes need no config file: they find the cluster via discovery, fetch the shared config and join as a standby. Don't copy a config file to them: its shared part would replace the cluster's.

Discovery uses UDP multicast on `239.255.80.67:8067`, which doesn't cross routers. A node behind one needs `peers` (or `GERTY_PEERS`) with one other node, e.g. `https://192.168.1.2:8067`; it learns the rest from there. On the Cluster page, **Pin** keeps a discovered peer in `peers`.

Keep the clocks in sync, e.g. with NTP: lease times and "newest change wins" rely on them. A peer whose clock is more than 10 s off gets a warning; more than 5 minutes off, nodes refuse each other's requests.

## Who serves DHCP

Every node asks every peer for its status every `heartbeat_secs`. A peer counts as alive if it answered within `failover_secs`.

- A primary always serves
- A standby serves once it has been up for `failover_secs` and no primary and no standby with a lower name is alive. Nodes without DHCP interfaces don't count

Use one primary: two primaries both serve.

## Replication

- **Leases** are pushed to all peers on every change. A peer that was unreachable gets a full exchange when it answers again. Per IP, the newest change wins
- **Config**: everything except `[node]` is one versioned document. Every edit raises its revision, and the highest revision replaces the others as a whole. Edits made to the file by hand are picked up on the next start

Replication is asynchronous: a lease acknowledged just before the primary dies may be unknown to the standby until the client rebinds.

## Network splits

If the nodes lose contact, a standby starts serving after `failover_secs` while the primary keeps serving. Both hand out addresses without seeing each other's leases, so two clients can get the same one. Clients that notice decline it and get another, and gerty reports the conflict.

Once the nodes reach each other again, leases merge per IP. Config edits made on both sides don't merge: the side with the lower revision loses its edits.

## Removing a node

Shut it down and remove it from `peers` wherever it's listed. Discovered peers are forgotten after an hour without an answer.

## Changing the peer secret

Set the new secret on every node and restart them. Nodes with different secrets can't talk to each other, and a standby that can't reach the primary starts serving.

There's nothing to delete. The CA is derived from the secret and never stored, and on start each node replaces its certificate in `state_dir` (`tls-cert.pem`, `tls-key.pem`) if the new CA didn't issue it. Browsers see the new certificate too, unless the node has its own.

## Security

- Peer requests and beacons are signed with HMAC-SHA256, using a key derived from the peer secret with Argon2. They are timestamped and work only once
- Nodes talk TLS 1.3 with X25519MLKEM768 only, using certificates from a CA derived from the peer secret, even where `tls_cert` is set. They accept no other CA
- Whoever has the peer secret can join the cluster and change the shared config
