## Why

Processes of an image machine see a `/proc` with process entries only and a `/dev` with four devices. `free` and `top` fail, Node reports no CPUs, `pytest -n auto` with `psutil` crashes, Python `multiprocessing` cannot create locks, bash `<(...)` fails and no program can open a terminal. These are the tools an agent runs when it tests a project.

The `subset=pid` restriction does not protect the machine from image root, which has every capability and can mount a full `/proc` itself. The boundary is the virtual machine.

## What Changes

- **BREAKING (guest view)**: `/proc` shows the guest-wide entries (`meminfo`, `cpuinfo`, `stat`, `mounts`, `sys` and others) by default, still read-only with `hidepid=2`.
- `/dev` gains `shm`, `pts`, `ptmx`, `fd`, `stdin`, `stdout`, `stderr`, `full` and `tty`.
- The host opt-in `foreground_guest_statistics` keeps its name and now adds only the isolation: PID namespace and reduced capabilities.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `oci-workspaces`: the default process filesystems of an image machine.
- `host-workspace-api`: what a host without the opt-in gives.

## Impact

`nestlet-agent` (mounts), the readiness fixture and host tests that assert the old view, `docs/runtime/README.md`. The agent is in the initramfs, so the guest assets are repinned and users get it with a new host release. System-disk machines and macOS guests do not change.
