# Design

## Why SQLite

Podman moved from BoltDB to SQLite when it needed queries; Docker keeps per-container JSON plus BoltDB for the shared indexes. Nestlet is heading for several users, objects that refer to each other (machines, volumes, mounts) and remote hosts. SQL gives uniqueness, foreign keys, transactions and migrations. `redb` (pure Rust key-value) was the alternative; it would make every lookup hand-written.

Cost: `rusqlite` with the bundled SQLite is C compiled from source. The release binaries are static musl, so the `binaries` job must prove it builds there.

## Layout

`<store>/nestlet.db`, plus `-wal` and `-shm` beside it while open. WAL needs a local filesystem. Pragmas on open: `journal_mode=WAL`, `synchronous=FULL`, `foreign_keys=ON`, `busy_timeout`. The state is tiny, so durability beats speed.

## Schema 1

```
volumes(name TEXT PRIMARY KEY, id TEXT NOT NULL, bytes INTEGER NOT NULL,
        state TEXT NOT NULL CHECK(state IN ('creating','ready','removing')),
        owner_uid INTEGER NOT NULL, created_at INTEGER NOT NULL,
        creator_pid INTEGER, creator_start INTEGER)
```

`creator_pid` and `creator_start` (from `/proc/<pid>/stat`) tell a live creator from a dead one without a lock file. `owner_uid` is the uid of the process that created it; nothing enforces it yet (that is `system-host`).

## Create and remove

- **Create.** One `BEGIN IMMEDIATE` transaction: refuse an existing name, sum `bytes` of all rows (any state) against the quota, insert `creating`. Build `.create-<name>.img` (mkfs), `link` it to `<name>.img`, then mark `ready`. A failure after the insert deletes the file and the row.
- **Remove.** Under `BEGIN IMMEDIATE`: the row must be `ready`; try the `flock` on the `.img` (busy means in use); set `removing`. Delete the file, then the row.
- **Lease.** Read the row (`ready`, ID matches), take the `flock`, then re-check that the row and the file are still the same, as today.

## Reconciliation

Run once when the store is opened:
1. `creating` rows whose creator is dead (pid absent or start time different): delete `.create-<name>.img`, the image if it was already linked, and the row.
2. `removing` rows: take the `flock`; if free, finish the removal. If a machine still holds it, leave the row.
3. `*.img` with no row, and no live `creating` row of that name: log, keep.

## What stays out

No import of the JSON manifests (accepted by the owner). No machines or mounts tables yet. No API change.

## Risks

- A SIGKILL between statements is safe by construction: every state is recoverable from the row plus the files. To be proven with a test that kills a host.
- The static build with C code in musl; the dependency policy (license MIT) must accept it.
- Two hosts of different versions on one store: the older one does not know the database and keeps using its JSON manifests, so it would not see the registry. Refusing is not possible before this change exists; documented.
