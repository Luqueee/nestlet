# Design

## Docker, for reference

A Docker container is a persisted configuration plus a writable layer; both survive `stop`, `start` and a daemon restart, and die with `docker rm`. Nestlet's equivalent is the machine's overlays plus its definition. Docker keeps the definition in JSON files under `/var/lib/docker/containers/<id>/`; Nestlet keeps it in the store database (`host-state`), with the disks as files beside it.

## Registry

Schema 2 adds:

```
machines(id TEXT PRIMARY KEY, name TEXT NOT NULL,
         state TEXT NOT NULL CHECK(state IN ('creating','kept','removing')),
         clean INTEGER NOT NULL, request BLOB NOT NULL,
         image_reference TEXT NOT NULL, image_digest TEXT NOT NULL,
         owner_uid INTEGER NOT NULL, created_at INTEGER NOT NULL)
UNIQUE INDEX machines_name ON machines(name) WHERE name != ''
```

`request` is the `CreateMachineRequest` as protobuf bytes (the API's own message, so the registry and the wire cannot drift). Rows exist only for machines that can be kept. A non-empty `name` is unique per store. The machine's directory is `<store>/machines/<id>/`; the instance directory (`nestlet-<pid>-<n>`) is created inside it.

## Directory and bases

`Resources::prepare_with_workspace` already takes a `run_root`. A keepable machine passes `<store>/machines/` instead of `<cache>/.run`, so `reap_dead_hosts`, which sweeps `.run`, never sees it. Before the overlays are created, `boot.qcow2` and the prepared image disk are hard-linked into the instance directory and the overlays are created on those links (qcow2 stores absolute backing paths, so a link inside the directory is what makes the machine self-contained). A cross-device link falls back to a copy.

## Ownership

An exclusive non-blocking `flock` on `<dir>/.lock`, taken at creation and at adoption and held by the host for the machine's life. The kernel drops it when the host dies. At host start a row whose lock is taken belongs to a live host and is left alone; a row with a free lock is the new host's to adopt or clean.

## Lifecycle

- **Create.** Make the directory and take its lock, insert `creating` (a taken name is refused here), link the bases and boot as today, then mark `kept` with `clean = 0`. The directory comes before the row and goes before it, so a row always has a directory and a directory without a row is a creation that died.
- **VM ends.** Whenever a machine's VM has exited (a stop, or a guest that powered itself off) set `clean = 1`; `start` sets `clean = 0` before booting, and back to 1 if the boot fails and the VM is gone.
- **Host stop.** Each keepable machine goes through the graceful power-off bounded by the shutdown timeout, then `clean = 1`, and its resources are released without removing the directory. Anything else is destroyed as today.
- **Delete.** `removing`, delete the directory, delete the row (the two-phase protocol of volumes).
- **Host start.** After the database opens: for each row, try the lock. Busy: skip. `creating` or `removing`: finish the removal. `kept` and `clean = 0`: the host died with it running, remove it. `kept` and `clean = 1`: check that the overlays and bases exist, then adopt: rebuild a stopped `Workspace` from the directory (listener socket, overlays, boot plan from the installed guest assets, `machine_stopped = true`) and register it under its ID and name. A failure removes the machine and logs why.

The adoption entry point is the piece of real design work: `Workspace` can only be built by booting today. It needs a constructor that takes an existing directory and a plan and starts in the stopped state. It is added to the runtime, not the backend trait, if `Backend` needs nothing new.

## Decisions

- **Definition, not metadata.** Storing the whole request costs one BLOB and removes a migration per feature.
- **Boot plan rebuilt, not recorded.** A host upgrade boots old disks with the new kernel and initramfs, as `nestlet setup` already assumes for fresh machines. The root disk stays the guest-assets `boot.qcow2` it was created on, hard-linked. Compatibility of a new kernel with an old root disk is not verified.
- **No image pin.** The prepared disk is linked into the machine, so the machine does not depend on the image catalog, and `RemoveImage` of its image is allowed. The host drops a kept machine's pin once it has booted.
- **NAT machines restart.** A user-mode NAT is plain data (forwards) plus a new passt per boot, so an image machine on it gets a restart plan like an offline one; a bridge still does not. This also lets a stopped NAT machine of any ownership boot again. A forward's loopback port is chosen again at adoption, since the old one may be taken.
- **Adoption is a runtime hook.** `Runtime::adopt` takes a machine directory and returns a stopped instance (`Workspace::adopt_stopped`); `Instance::keep` leaves the disks behind (`Workspace::keep`). Neither is part of the backend trait.
- **Not kept: anything with state outside its directory.** Volumes, forks, snapshots, bridge addresses.

## Risks

- Disk use: a kept machine holds its own copy-on-write overlays plus links to the bases; when the cache is on another file system the prepared disk is copied once per machine. Nothing expires machines; `nestlet ps` lists them and `nestlet rm` frees them.
- The unix socket path of a kept machine lives under the store; a very long `$XDG_STATE_HOME` can exceed the 108-byte limit. The same limit applies to `.run` today.
- Names unique per store: a private SDK host and the CLI's host can no longer both keep a machine with the same name.
- Guest-protocol breaks across versions: a kept machine boots with the current agent. None is known.
- A SIGKILL between statements of a creation or removal must leave something recoverable; to be proven with the same row-and-file simulation as volumes, plus one real kill.
