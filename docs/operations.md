# Operations

## Files

The config file (`/etc/gerty/config.toml` by default) is rewritten whenever the config changes: edits in the UI, changes from peers, and plain passwords or tokens that gerty replaces with their hashes. Formatting and comments aren't kept.

Edits made by hand take effect on the next start. In a cluster they become a new revision and reach the other nodes.

`state_dir` (`/var/lib/gerty` by default):

| File | |
|---|---|
| `leases.jsonl` | lease journal |
| `devices.json` | every device that ever held a lease; a broken file is moved to `devices.json.broken` |
| `session.key` | signs login cookies |
| `tls-cert.pem`, `tls-key.pem` | generated certificate |
| `shared-config.sha256` | fingerprint of the shared config, to notice hand edits |
| `vendors.txt`, `filters/` | downloaded vendor and block lists |

## Backup and restore

Back up the config file, `leases.jsonl` and `devices.json`. Everything else is recreated, but a new `session.key` logs everyone out and a new certificate makes browsers warn again.

In a cluster, a node that lost everything only needs the peer secret: it gets config and leases from its peers.

## Upgrading

Stop gerty, replace the binary, start it. Nodes of different versions may not understand each other, so upgrade all nodes together.

## Moving the primary

On the Cluster page, set the current primary to standby, then the new one to primary. Both take effect on save. In between, the standby with the lowest name serves.

## Logs

gerty logs to stdout; under systemd, `journalctl -u gerty`. `RUST_LOG` sets the level, also per module, e.g. `RUST_LOG=info,gerty::dhcp=debug`.
