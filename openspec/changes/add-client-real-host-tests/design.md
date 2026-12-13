## Context

`createNestletClient({ socketPath })` connects to a borrowed host and skips the `/dev/kvm` check that a launched host needs. `nestlet-host CONFIG.json` starts with placeholder asset files, an existing cache directory, executables for `qemu` and `qemu_img` and a catalog directory; a workspace start then fails during preparation. Probe result on the lab host: an unknown image gives `HostRpcError` code 3; a catalog image that cannot be prepared gives a lease whose `failed` rejects with `Workspace renewal failed` and whose `status.state` is still `starting`.

## Decisions

- **Borrowed host, spawned by the test.** The test owns the process and socket directory (mode 0700), uses a short lease and kills the host in `finally`. A launched private host is not covered.
- **Binary location.** `NESTLET_HOST_BIN` names the built host. If it is unset the suite is skipped locally with a message. If `NESTLET_REQUIRE_REAL_HOST=1` it fails instead; CI and `verify.sh` set it, so a missing binary cannot produce a green run.
- **Characterize, do not bless.** Assertions cover what the contract states: error classes, release confirmation, cleanup, no hang when the host dies. The `renewal failed`/`starting` behavior is recorded in the change, not asserted as correct.
- **CI.** A job in the pull-request workflow restores the Cargo cache, builds `nestlet-host` and runs the suite, in parallel with the existing jobs. `verify.sh` builds the host before the client gate.

## Decision: expose the failure reason

The cause of `renewal failed` / `starting`: the renewal monitor fails the lease as soon as the host rejects a renewal, which happens when the host ends the workspace, before the status monitor has inspected it. The lease now inspects once after a failed renewal, stores that status, and fails with `Workspace is <state>; host reported <kind>` when the host ended it; only if the inspection also fails does it keep the generic renewal error. `WorkspaceStatus.primaryFailure` and `cleanupFailure` are the union `WorkspaceFailure` (the seven host kinds, kebab-case) instead of `Nestlet failure kind N`. Existing assertions on the old string are updated; nothing else relied on it.

## Observed

With the host killed mid-lease, `failed` rejects and `close` rejects after about 15 s (the client's release deadline) with an error naming the workspace, socket and last state. That is bounded and documented behavior, so the suite asserts it rather than treating it as a hang.

## Risks

Placeholder assets rely on the host's current startup checks; a stricter check will break the fixture and must be updated with it. The suite proves wire and lifecycle behavior only, not that a guest runs.
