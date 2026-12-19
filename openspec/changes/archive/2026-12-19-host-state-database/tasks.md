## 1. Database

- [x] 1.1 Add `rusqlite` (bundled) pinned; `cargo deny check bans sources` passes and the static musl build with zigbuild links
- [x] 1.2 `state` module: open, pragmas, mode 0600, versioned migrations, refusal of a newer or unreadable database
- [x] 1.3 Schema 1 with the `volumes` table

## 2. Volumes

- [x] 2.1 Move create, remove, open, lease and total onto the database, with the two-phase protocol and the quota inside the transaction
- [x] 2.2 Reconciliation when the store is opened; log orphan images
- [x] 2.3 Remove the creation lock file and the JSON manifest code

## 3. Tests

- [x] 3.1 Unit: migrations, newer and damaged database, two-phase failure points, orphan image kept
- [x] 3.2 Two hosts (two connections) creating the same name and filling the quota
- [x] 3.3 Real QEMU: the existing volume tests. The killed-host cases are covered by rows left as a dead creator or remover leaves them, not by killing a real host
- [x] 3.4 Rig on both nodes

## 4. Docs

- [x] 4.1 Store layout, WAL and local-filesystem requirement, volumes docs, the note about volumes of earlier hosts
