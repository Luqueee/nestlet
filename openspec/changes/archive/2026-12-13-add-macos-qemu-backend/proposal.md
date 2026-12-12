# Proposal

## Why

Nestlet launches Linux microVMs on QEMU/KVM behind the `nestlet-vmm` backend contract. The goal is now to run **macOS guests on a Linux x86-64 host** with the same workspace model: build an image once, then start each VM from it quickly. This supersedes the paused `add-vz-linux-backend` plan (Linux guest on an Apple Silicon host), which stays uncommitted and unchanged.

A lab at `/data/projects/macos-lab` (outside this repository) measured the feasibility on one host (AMD Ryzen 7 9700X, Linux 7.3.8, QEMU 11.1.4/KVM, macOS Sonoma 14.6.1 and 14.8.9 Intel guest, OpenCore from OSX-KVM, 4 vCPU, 6 GiB). All figures are single runs unless stated; they are evidence of feasibility, not a performance guarantee.

| Fact | Measurement |
| --- | --- |
| First install | about 30 min (about 10 min download/stage, about 12 min install, Setup Assistant at about 23 min). Paid once per image |
| Cold boot to login | about 35 s plus about 8 s firmware |
| Memory snapshot restore, `mapped-ram` + `multifd(4)` + `direct-io`, cold page cache | 3.35 s to running, guest answers a click 0.14 s later (6 GiB state, 6.0 GB file) |
| Restore, compacted raw base + qcow2 overlay, desktop state, serial device, cold cache | 3.3-3.9 s to running (3 runs, quiet host); 4.9-5.6 s (5 runs) while the host was also running other VMs and image conversions (overlap inferred, not proven); first SSH reply +0.5 s |
| Restore under host memory pressure (about 7.7 GB available), earlier snapshot | 4.6 s and 7.9 s to running; first SSH reply 5.2 s and 9.4 s |
| Disk after a normal install | 30 GB allocated, 19.0 GB used by APFS |
| Disk after zero-filling free space and re-flattening | 19.36 GB; with zstd qcow2 compression 15.5 GB |
| Control channel | `-device isa-serial`: macOS exposes `/dev/cu.serial1` with no guest install; guest to host about 60 to 110 KiB/s; host to guest stalled on a 32 KiB unpaced burst (cause unknown); reliable with 1,024 B frames and one ACK per frame: 1 MiB in 5 of 5 runs at about 61 KiB/s |
| Serial across restore | with a minimal perl agent: first ACK on a new connection in 3 of 3 idle and 3 of 3 mid-frame restores, without guest action; the interrupted frame is lost and must be retransmitted |
| After restore | a new TCP connection works; a connection open at save time does not survive; the guest clock stays at the save time and does not resync within 2 min |

Constraints found: macOS needs host `kvm.ignore_msrs=Y` (root-only, not persistent); the working CPU model is a Skylake-Client variant without HLE, RTM and invtsc; macOS is not exposed `PCID` by this host; `Haswell-noTSX` reset at kernel handoff. One flat qcow2 of the compacted disk did not list macOS in the OpenCore picker in three boots, while the same bytes as `raw` did. Four regenerated flat qcow2 files (including one built with the same command, and one at 6144 MiB) all listed macOS, so the failure was not reproduced and its cause is unknown (the original file no longer exists).

## What Changes

- Add `Os::MacOs` and `Platform::MACOS_X86_64` to `nestlet-vmm`, and make boot a property of the spec: `Boot::Direct` (today) and `Boot::Uefi` (OVMF code and variables, an OpenCore disk, no kernel or initramfs).
- Add `Boot::Restore`: launch the same machine from a memory state file and disks, as an alternative to a cold boot, with a clear failure when the state does not match the machine.
- Add a macOS QEMU backend: q35, `isa-applesmc`, OVMF pflash, OpenCore on SATA, SATA root disk, user-mode networking, and `isa-serial` bound to the runtime-owned control socket. It declares `macos/x86_64`.
- Define a **macOS image bundle**: a directory with a verified manifest naming a raw base disk, the OpenCore image, OVMF variables, an optional memory snapshot, CPU model, memory and QEMU version. Workspace disks are qcow2 overlays over the raw base.
- Add a Darwin guest agent that speaks `nestlet.control.v3` over the serial device with bounded chunks, and resynchronizes the guest clock after a restore.
- Add the one-time image build as a documented, manual, human-attended procedure, plus a compaction step (zero free space, flatten to raw).
- Do not change the Linux path: guest control protocol, `nestlet.host.v1`, CLI flags and the Linux command line stay as they are.

## Out of scope

- Automating the install or Setup Assistant, or accepting any licence on behalf of a user.
- macOS arm64 guests, `vmapple`, Virtualization.framework, Mac hosts.
- A custom KVM VMM: no measurement shows that it beats QEMU restore at about 3.4 s. Revisit only with lazy `mmap`/`userfaultfd` loading measured against this baseline.
- Copy-on-write forks of a running guest, concurrent restores sharing one memory file, long-term soak, and a claim of 3 s startup.
- Running macOS in CI: the image is about 20 GB plus about 6 GB of memory state, and it needs host kernel settings CI cannot be assumed to have.
- A public network or host forwards beyond what QEMU user networking already offers to the Linux guest.
- Any statement about Apple licensing. Apple's licence terms for macOS in virtual machines are the operator's responsibility; this change makes no compliance claim and does not distribute macOS.

## Capabilities

### New Capabilities

- `macos-guest`: the macOS platform, UEFI/OpenCore boot, image bundle, snapshot restore launch, serial control transport, Darwin agent obligations, clock handling, host preconditions and the evidence the project may claim.

### Modified Capabilities

None. Existing capabilities are unchanged for Linux guests. `guest-control` (in change `split-images-and-unify-guest-control`, not yet archived) is reused as is.

## Impact

`crates/nestlet-vmm` (platform, boot, `MachineSpec`, a `qemu` macOS module, disk format for a raw base), `crates/nestlet-runtime` (backend selection and `BackendConfig`, bundle verification, restore launch, post-restore clock step, platform-dependent paths now fixed to Linux), a new Darwin agent crate or build target outside the default workspace until a decision, `packages/client` host config, `crates/nestlet-runtime/tests/conformance` (macOS cases gated by an explicit bundle path), docs. Unpublished crates: no compatibility promise. The only environment exercised so far is the lab host above; this change claims nothing for other CPUs, kernels or QEMU versions until measured there.
