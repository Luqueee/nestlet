## Decisions

**Mode.** `--system` flag; the units pass it. The host needs euid 0 for it and ignores `XDG_*`/`HOME`. Without the flag nothing changes, including root running a user host (SDK private hosts, `sudo nestlet-host`).

**Caller.** The accept loop already reads `peer_cred`. It now attaches the uid to the connection (tonic's `UdsConnectInfo` in the request extensions) and every handler receives `Caller { uid }`. A user host has one caller, its own uid; `only_host_user` stays. A system host serves any readable uid.

**Ownership.** `machines` and `volumes` rows already carry `owner_uid` (today always the host's uid). Schema 3: name uniqueness becomes `(owner_uid, name)` for machines (partial index) and volumes (table rebuild: STRICT table, new primary key `(owner_uid, name)`, rows copied). In memory, the machine registry keys stay IDs; `resolve(registry, source, caller)` and the id lookup return `NOT_FOUND` when `owner != caller`. Snapshots take the owner of their machine. The same error for "missing" and "not yours" keeps existence private. Kept machines already store `owner_uid`; adoption restores it instead of the host's uid.

**Name scoping.** Machine and volume names are unique per owner (schema 3: `machines_name` on `(owner_uid, name)`; `volumes` keyed by `(owner_uid, name)` with a `stem` column that is the image's file name, the plain name for volumes of older hosts and `<uid>+<name>` for new ones, so no file is renamed). Request IDs and snapshot names are map keys scoped by the caller's uid in memory; snapshot directories are `<uid>+<name>`. `+` is not a name character, so no two users share a path.

**Disks.** Sealed system disks have one id namespace. A `disk_owners` table records who sealed each; `GetDisk` and starting from a disk check it, and a disk without a row (imported by the operator) is everyone's. A taken disk id is `ALREADY_EXISTS` for everyone (the id is global).

**passt.** The distribution's AppArmor profile of passt (Debian 13, Ubuntu) lets it create files only under `/tmp`, `$HOME` and libvirt's directories, so a root host cannot keep passt's socket and pid file in the store. A system host keeps them in a private root-owned `/tmp/nestlet-passt-<pid>` (`QemuBackend::with_passt_dir`), removed with the machine's passt.

**No admin.** Root is a user like any other, as in `peer_allowed` today. The only root power is on images. Rationale: no proto field shows owners, so a cross-user list would be ambiguous. Operators clear everything by stopping the host and deleting machines in the store.

**Images.** One catalog. `tags.json` gets an optional `owners: {tag: uid}`, absent meaning root. Load, build, publish and tag record the caller; moving or removing an owned tag needs the owner or root; digest removal and prune need root. Pull may move any tag (the registry is the authority) and hands it to root. Rejection is `PERMISSION_DENIED` naming the tag. A user host does not enforce this (one user).

**Limits.** Two optional config fields, checked where `max_machines` and the volume quota are checked, counting rows of the caller.

**Setup.** The unit points to a root-owned copy of `nestlet-host` in `/usr/local/libexec/nestlet/` because `install.sh` puts binaries in a user's `~/.local/bin`, which that user can replace. Setup checks that every directory of the path is root-owned and not group/other-writable. Units: `SocketMode=0666`, `KillMode=mixed`, `TimeoutStopSec` above `SHUTDOWN_BOUND`; the daemon is socket-activated like the user one. `ProtectHome=yes` and `NoNewPrivileges=yes` are tried on a real machine and dropped if QEMU, passt or the bridge break.

**Discovery.** CLI and SDK try `/run/nestlet/host.sock` first (user choice), checking owner root and mode before connecting. The socket dir is 0755 root, so only root can plant it.

## Alternatives rejected

- Daemon as a dedicated user instead of root: safer against a guest escape, same ownership model. The owner chose root for simplicity with bridges and the later virtiofsd. Revisit with `shared-volumes`.
- Per-owner image catalogs: removes the tag-ownership rules but duplicates layers and changes the catalog layout.
- A root admin that sees all machines: needs an owner field in the API.
- Inferring the mode from the uid: surprises `sudo` users and SDK hosts run as root.

## Open risks

- Any local user can use host CPU, memory and disk up to the limits; the per-user limits are off by default.
- A guest escape in any user's machine is root.
- Image tags are the only cross-user write surface; a user can still add images other users may later run.
- Upgrading a store of schema 2 migrates in place; a downgrade is not supported.
