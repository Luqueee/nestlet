# Proposal

## Why

The host's durable metadata is spread over loose JSON files (`volumes/<name>.json`, written last and published with a hard link) and over memory. What comes next needs more: machines kept across a host restart, shared volumes, an owner per object, and later remote hosts. Each of those needs transactions, names that are unique by construction, references between objects and schema migrations. Without one place for them each feature would invent its own manifest.

## What Changes

- **One database per store.** `<store>/nestlet.db`, a SQLite file with mode `0600`, opened by every host that uses the store: the host of the CLI and the private hosts of the SDKs. WAL, `synchronous=FULL`, foreign keys on, a busy timeout. The schema version is `PRAGMA user_version`; migrations only go forward and a host refuses a database newer than itself.
- **The volume registry moves into it.** It is the first consumer because volumes already exist, are durable and have a name, a size and an ID. A `volumes` table holds name, ID, bytes, state, owner uid and creation time. The `.img` files stay files. Creation checks the host's total quota in the same transaction that inserts the row; the creation lock file goes away. The `flock` on the `.img`, which says a machine owns the volume right now, stays: it is run-time ownership, not metadata.
- **Two-phase create and remove.** Create inserts a `creating` row with the creator's pid and start time, builds the file, then marks it `ready`. Remove marks `removing`, deletes the file, then deletes the row. When a store is opened, a reconciliation finishes what a dead creator or remover left.
- **An `.img` without a row is never deleted by the host.** It may be user data. It is logged and left; only the temporary `.create-*` files are swept, as today.
- **A damaged or unreadable database stops the host** with a message that names the file. The host never recreates it silently, since that would orphan every volume without telling anyone.
- **No import.** The JSON manifests are not read: no released version stores volumes this way for users that matter, and the owner accepts it. They are not deleted.
- **Nothing else.** The machines table arrives with `persistent-machines` and the mounts table with `shared-volumes`. No schema is created for something nobody uses yet.

No change to the API or the SDKs.

## Capabilities

### New Capabilities
- `host-state`: the host's durable metadata lives in one transactional database per store, with versioned migrations and crash-safe creation and removal.

## Impact

`crates/nestlet-runtime/src/volumes.rs`, a new `state` module, where the store is opened in `host_grpc.rs`, `Cargo.toml` and `Cargo.lock` (`rusqlite` with bundled SQLite), the dependency policy, docs for the store and for volumes, and the volume tests. Volumes created by an earlier host through JSON manifests are no longer listed; their `.img` files stay on disk.
