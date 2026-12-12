# Design

## Context

`Backend::launch(&MachineSpec, control_socket)` assumes Linux direct boot (`DirectBoot { kernel, initramfs, cmdline }`) and a virtio-serial port named `nestlet.control`. A macOS guest has no kernel to hand over, boots through UEFI and OpenCore, and has no known virtio-serial or vsock driver. The lab showed what does work; this design keeps the backend contract and widens only what must change.

## Decisions

### 1. Boot becomes a sum type; restore is a boot mode

`MachineSpec.boot` becomes `Boot`:

- `Direct(DirectBoot)`: unchanged.
- `Uefi(UefiBoot { firmware_code, firmware_vars, loader_disk })`: OVMF pflash (code read-only, variables per machine) plus the OpenCore disk, attached read-only with a throwaway layer (`snapshot=on` in QEMU).
- `Restore(RestoreBoot { state, ... })`: the `Uefi` machine definition plus a memory state file, started with `-incoming defer` and driven over QMP.

Restore is not a second backend: it is the same machine description, so a mismatch is detectable. A restore that cannot be proven compatible fails before the guest runs; it never falls back to a cold boot silently, because a silent fallback hides a 30 s cost behind a 3 s expectation.

Alternative rejected: a separate `RestoreBackend` trait. The machine definition must be identical to the saved one, so splitting it duplicates the definition.

### 2. Image bundle and compatibility key

A bundle is a directory with `manifest.json` and files. The manifest names each file with a SHA-256 and size, and records `qemu_version`, `machine`, `cpu_model`, `memory_mib`, `vcpus`, and whether a memory state is present. A memory state is valid only with the exact disk content, OVMF variables, CPU model, memory size, QEMU build and device set it was saved with (`mapped-ram` files are not portable across QEMU versions in general). Restore requires every one of those to match the manifest; the runtime refuses otherwise.

Disks: a memory state was saved against the base disk **plus the writes made before the save**, so the bundle carries that layer as a `golden_overlay` (qcow2 with a relative backing path to the raw base) and workspaces layer over it; a memory state without it is rejected. Base is `raw` (it listed macOS in every boot; a flat qcow2 of the same bytes failed once for an unknown reason and could not be reproduced, so raw is the conservative choice). The bundle build ends with a boot check (picker lists macOS, the guest answers) before the manifest is written. Opening a bundle checks paths and sizes only; hashing a 64 GiB logical base takes about 30 s and a 6 GiB state about 4.4 s on the lab host, which would swamp a 3 to 5 s start, so the full hash check is an explicit operation run when a bundle is installed. Per-workspace state is a qcow2 overlay with the raw base as backing file. This is the expected arrangement and has **not** been measured; the first task verifies it before anything is built on it.

Alternative rejected: store the memory state inside the base disk. The state file is 6 GiB, is read once per start, and must be read with `direct-io` and `multifd` to hit the measured time; a separate file is required for that.

### 3. Control transport: ISA serial, framed and paced

QEMU binds `-device isa-serial` to the same runtime-owned control socket the Linux guest uses through virtio-serial. macOS exposes the device with no guest install. The Darwin agent opens `/dev/cu.serial1` raw. Because host to guest stalled on a 32 KiB burst (cause still unknown after measurement; the minimal agent only counts fully validated frames, so where the bytes are lost was not located), the transport contract is: framed messages (magic, length, sequence, payload, checksum), the host sends one frame of at most 1,024 data bytes and waits for its matching acknowledgement before the next (window 1). Measured with a perl minimal agent: 1 MiB delivered with zero loss in 5 of 5 runs at 60.6 to 61.8 KiB/s; windows of 2 and 4 chunks of 512 and 256 B were also lossless but slower (about 48 to 60 KiB/s). This is the best of the settings tried, not a proven optimum. A later investigation confirmed the unpaced burst loses bytes inside the guest path (counted right after `sysread`, before any parsing), found no tty or QEMU-side fix, and saw failures with 2048 B frames and with 1,024 B frames at window 2; a frame therefore carries a checksum and every wait a timeout, and the window stays 1. The agent may send at will (about 60 to 110 KiB/s measured). The transport is a control channel; large data (images, files) moves on disks, not on this channel.

After a restore the saved guest process keeps its serial file open but the host chardev is new. Measured with the minimal agent: a client connecting to the new socket right after `cont` got a valid ACK in 3 of 3 idle restores and 3 of 3 restores taken with a frame cut in half, with no action inside the guest. In the cut-frame case the host retransmitted the frame and the agent discarded the partial bytes and accepted the retry. So the host must treat an unacknowledged frame as lost and retransmit it, and must start a new negotiation; a stale connection is never reused across a restore. Retransmission can duplicate effects, so the protocol needs sequence numbers and the agent must not re-run a non-idempotent request.

Alternative rejected: control over TCP through user networking. A connection open at save time did not survive the restore, the control path would depend on guest network state and slirp, and `example.com` HTTPS reset in cold boots as well (unexplained), so network reliability is not a base to build on.

### 3b. Link layer and agent

The serial port is lossy and the guest port survives a restore while the host connection does not, so tonic does not run on it directly. `nestlet_protocol::link` is a stop-and-wait ARQ over HDLC-style framing: frames are delimited by `0x7e`, bytes `0x7e`/`0x7d` inside a frame are escaped, each frame carries a kind, a sequence and a CRC-32, payloads are at most 1,024 bytes, and one frame is outstanding at a time. (A first draft with a magic and a length field was abandoned because a payload could embed a valid frame; byte stuffing removes that ambiguity.) The host opens a session with RESET(id) and the passive guest discards all old session state on a new id, which is how a restore is recovered. The host wraps the control socket with `nestlet_runtime::serial_link::bridge`, which yields an ordinary stream, so readiness and `GuestControl` are unchanged. The Darwin agent (`nestlet-agent` built for macOS) listens on `/dev/cu.serial*` and serves `nestlet.control.v3` over each session: guest-root `Start` and `Stop`, and the new `SetClock`. The protocol change is additive: `OS_MACOS`, `CAPABILITY_SET_CLOCK` and the `SetClock` RPC; Linux agents answer `SetClock` with Unimplemented and do not advertise the capability.

### 4. Clock

A restored guest resumes with the clock it had when saved (guest wall clock and monotonic counter were identical across three restores at different host times; the lag was about 40, 67 and 93 s) and did not correct itself within 2 minutes. The guest cannot be shown to detect a restore by itself (not tested), so the host drives it: after the control session is negotiated the runtime sends the host's UTC time and the agent sets the guest clock before any workload command is accepted. A restore is not reported ready until that step succeeds or fails explicitly.

### 5. Host preconditions are checked, not changed

macOS under KVM on this host needed `kvm.ignore_msrs=Y`. The runtime reads `/sys/module/kvm/parameters/ignore_msrs` and fails a macOS launch with an actionable error if it is not `Y`. It never writes it and never needs root.

### 6. Image build is outside the launch path

The installer download, partitioning, Setup Assistant and account creation need a human and a licence decision; automating them is out of scope. The build procedure is documented, ends with zero-fill, flatten to raw and `shutdown -h now`, then a first cold boot to the desired desktop state and a memory save. Only the resulting bundle is an input to Nestlet.

## Risks

| Risk | Handling |
| --- | --- |
| Restore time 4.6 to 7.9 s under memory pressure vs 3.35 s measured | Report measured values with conditions; the 3 s target is not a requirement |
| Host to guest stall on bulk data | Chunked and paced transport with application ACK; re-measure |
| One flat qcow2 did not boot, unexplained, not reproduced | Raw base; mandatory boot check at the end of the bundle build; verify qcow2 overlay over raw before use |
| Unexplained HTTPS reset to one host | Not used as a gate; control does not depend on the guest network |
| Memory state invalidated by any change | Compatibility key in manifest; fail closed |
| `ignore_msrs` and CPU model are host-specific | Documented precondition; claims limited to the lab host |
| Licensing | Out of scope; stated in the proposal |
