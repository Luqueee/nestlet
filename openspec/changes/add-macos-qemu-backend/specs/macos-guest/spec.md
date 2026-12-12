# Spec Delta

## Purpose

Define how Nestlet runs a macOS (Intel) guest on a Linux x86-64 host with QEMU/KVM from a prebuilt image bundle, including a restore launch mode, the serial control transport, post-restore clock handling and the limits of what may be claimed.

## ADDED Requirements

### Requirement: macOS is a distinct guest platform
The backend SHALL declare `macos/x86_64` only when it can launch a macOS machine. A request for a platform the backend does not declare SHALL fail before any resource is created. Linux guest launches SHALL behave as before.

#### Scenario: Platform mismatch
- **WHEN** a macOS bundle is requested on a backend that declares only Linux platforms
- **THEN** the request fails before a disk, socket or process is created

### Requirement: Bundle integrity is verified before launch
A macOS image bundle SHALL carry a manifest listing every file with a SHA-256 and size and the machine parameters it was built with. The runtime SHALL verify those values and reject a missing, extra-claimed or mismatched file before launching.

#### Scenario: Corrupted disk
- **WHEN** a bundle disk differs from its manifest hash
- **THEN** launch fails and no guest runs

### Requirement: Restore fails closed
Launching from a memory state SHALL require that the disk content, firmware variables, CPU model, memory size, vCPU count, machine definition and QEMU build match the manifest. If any differs, or the state file is missing or unreadable, the launch SHALL fail with the mismatching item named. It SHALL NOT start a cold boot instead.

#### Scenario: Different QEMU build
- **WHEN** the installed QEMU version differs from the one recorded in the manifest
- **THEN** a restore launch fails naming the version and does not cold boot

### Requirement: Workspaces never modify the bundle
Workspace writes SHALL go to a per-workspace overlay over the bundle base disk and to per-workspace firmware variables. The bundle files SHALL NOT be opened for writing by a launch.

#### Scenario: Two workspaces from one bundle
- **WHEN** two workspaces are created from the same bundle and one writes a file in the guest
- **THEN** the other workspace and the bundle base disk are unchanged

### Requirement: Control uses the serial device and survives restore
The macOS backend SHALL provide the control stream through an ISA serial device bound to the runtime-owned control socket. The host SHALL send in bounded chunks with application acknowledgement. After a restore the host SHALL start a new negotiation and SHALL NOT reuse a connection from before the save.

#### Scenario: Control after restore
- **WHEN** a workspace is started from a memory state
- **THEN** the runtime negotiates a new control session before accepting commands

#### Scenario: Large host-to-guest payload
- **WHEN** a payload larger than one chunk is sent to the guest
- **THEN** it is delivered completely or the operation fails within its deadline; it never hangs indefinitely

### Requirement: The guest clock is corrected after restore
After a restore and a successful negotiation, the runtime SHALL set the guest clock from the host clock before reporting the workspace ready for commands. A failure to set it SHALL fail the start.

#### Scenario: Clock behind after restore
- **WHEN** a guest resumes with a clock behind the host
- **THEN** the guest reports a time within the declared tolerance of the host before the first command runs

### Requirement: Host preconditions are verified, never changed
A macOS launch SHALL check that `/dev/kvm` is usable and that `kvm.ignore_msrs` is `Y`. If not, it SHALL fail with a message naming the missing condition. The runtime SHALL NOT modify host kernel parameters.

#### Scenario: ignore_msrs disabled
- **WHEN** `/sys/module/kvm/parameters/ignore_msrs` is `N`
- **THEN** launch fails before QEMU starts and the message names the parameter

### Requirement: Evidence statements are bounded
Documentation SHALL state macOS startup times with the host, bundle, memory condition and number of runs, SHALL NOT state a fixed startup guarantee, and SHALL NOT assert Apple licence compliance, platform support beyond the verified host, or security isolation properties not tested.

#### Scenario: Reviewing documentation
- **WHEN** the macOS documentation is reviewed
- **THEN** every number carries its conditions and no compliance claim appears
