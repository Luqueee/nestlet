## Why

Nestlet runs as a daemon of one user. On a shared Linux server every user must run `nestlet setup`, own a copy of the guest assets, a store and a cache, and none of them can share a machine, an image or the host's limits. A server operator wants one host for everyone.

## What Changes

- `nestlet setup` (as root) installs a **system host**: a root daemon with socket `/run/nestlet/host.sock`, state in `/var/lib/nestlet`, units in `/etc/systemd/system`. It is the default behavior; `nestlet setup --user` keeps today's rootless install.
- Any local user connects. The host reads each connection's uid and isolates machines, snapshots and volumes by it; another user's resource is "not found". Names are scoped per owner.
- One shared image catalog. Tags belong to their creator; only root removes digests or prunes.
- Optional per-user limits: `max_machines_per_user`, `volume_quota_bytes_per_user`.
- CLI and SDKs try the system socket first and check that root owns it.
- `nestlet-host --system` selects the mode. It is not inferred from the uid, so `sudo` or an SDK private host run as root stay user hosts.
- No proto, no SDK API change; the owner is the connection's uid.

## Impact

- Specs: new `system-host`; `host-socket-access`, `host-installation`, `workspace-cli`, `host-state`, `machine-volumes` modified.
- Code: `nestlet-host` (mode, caller, ownership in the registry and the catalog, schema 3), `nestlet setup`, CLI discovery, both SDKs' discovery.
- Behavior of a user host does not change.
- Risk: a root daemon open to every local user. A guest escape or a host bug is root on the machine. The operator can narrow the socket; the docs say so. Shared images mean a user's image is code that another user may run in a guest.
