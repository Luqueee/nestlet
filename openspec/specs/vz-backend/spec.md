# vz-backend Specification

## Purpose

Define the Virtualization.framework backend: the Linux aarch64 guest machine it launches on a macOS aarch64 host, how the guest control channel reaches the runtime, how the VM process is owned, its raw copy-on-write disks, the capabilities it declares, platform-aware OCI preparation, macOS host support and the evidence that may be claimed for it.

## Requirements

### Requirement: VZ backend selection
Host configuration SHALL select the VZ backend with `{"kind": "vz", "helper": <absolute path>}` and MAY set `"guest"` to `"linux"` (the default) or `"macos"`; `"macos"` SHALL also set `"bundle"` to an absolute path. The host SHALL reject that selection on a host that is not macOS on aarch64, SHALL reject a missing or non-executable helper, an unknown guest, a macOS guest without a bundle and a bundle with a Linux guest, naming the problem, before any instance resource is created.

#### Scenario: Valid selection
- **WHEN** the host configuration names the VZ backend with an executable helper on macOS aarch64 and no guest
- **THEN** the host uses that backend for every workspace and its guest platform is Linux aarch64

#### Scenario: macOS guest selection
- **WHEN** the configuration sets `"guest": "macos"` with an absolute bundle path on macOS aarch64
- **THEN** the host uses that backend for every workspace and its guest platform is macOS aarch64

#### Scenario: Wrong host or helper
- **WHEN** the selection is used on another operating system or architecture, or the helper path is relative, missing or not executable, or the guest is unknown, or a macOS guest has no bundle, or a Linux guest has one
- **THEN** the host rejects the configuration and starts nothing

### Requirement: Backend declares guest platform and console
Each backend SHALL declare its guest platform and, where the guest has one, the guest kernel console device. The host SHALL take the workspace platform and the kernel console argument from the selected backend and SHALL NOT assume Linux x86-64 or `ttyS0`; a backend that declares no console SHALL NOT receive a kernel command line.

#### Scenario: QEMU unchanged
- **WHEN** the QEMU backend is selected
- **THEN** the guest platform is Linux x86-64 and the kernel command line uses `console=ttyS0` as before

#### Scenario: VZ guest
- **WHEN** the VZ backend is selected with a Linux guest
- **THEN** the guest platform is Linux aarch64 and the kernel command line uses the console the backend declares

#### Scenario: VZ macOS guest
- **WHEN** the VZ backend is selected with a macOS guest
- **THEN** the guest platform is macOS aarch64 and no kernel command line is built

### Requirement: Linux guest machine on Virtualization.framework
The VZ backend SHALL boot the supplied Linux kernel and initramfs directly with the supplied command line, vCPU count and memory, attach disks as virtio block devices in the order of the machine description, attach an entropy device so the guest's random pool is initialized, and attach no graphics, audio or shared-directory device. It SHALL attach one virtio network device, with the MAC address the runtime names, only when the machine asks for networking.

#### Scenario: Disks and resources
- **WHEN** a workspace starts with a root disk, a workspace disk and an input disk, 2 vCPUs and 512 MiB
- **THEN** the helper is given exactly those values and the disks in root, workspace, input order, with read-only marked where requested

#### Scenario: Invalid configuration
- **WHEN** the framework rejects the machine configuration
- **THEN** the helper exits non-zero with the framework's reason on stderr and start fails with that reason as backend diagnostics

#### Scenario: Machine without networking
- **WHEN** a machine starts without asking for networking
- **THEN** its guest has no network device other than its loopback

### Requirement: Control channel through the named console port
The VZ backend SHALL connect the guest control channel to the runtime-owned control socket through a virtio console port named `nestlet.control`, passing bytes unchanged in both directions. Readiness bytes and the control protocol SHALL be identical to those used with QEMU. The guest agent SHALL NOT depend on the host side of the port being connected when it opens it. The guest boot console SHALL be captured as diagnostics and SHALL NOT be mixed into the control channel.

#### Scenario: Readiness through the port
- **WHEN** the guest agent writes its readiness bytes to the `nestlet.control` port
- **THEN** the runtime reads them from its control socket exactly as with QEMU and negotiates control normally

#### Scenario: Host connects after the guest opens the port
- **WHEN** the guest agent opens the port before the host side has connected
- **THEN** the agent still completes readiness and control negotiation, whatever the order of the two events

#### Scenario: Control socket unavailable
- **WHEN** the helper cannot connect to the control socket
- **THEN** it exits non-zero naming the socket and start fails with cleanup attempted

### Requirement: Helper process owns the VM
Each VZ machine SHALL be one helper process. The helper SHALL exit when its VM stops or when the runtime that started it is gone, however that runtime ended, and SHALL stop the VM when it exits for any reason. The runtime SHALL treat helper exit as machine exit and SHALL terminate the VM by terminating the helper. Helper stderr SHALL be reported only as diagnostics labelled `vz`.

#### Scenario: Guest powers off
- **WHEN** the guest stops itself
- **THEN** the helper exits with status 0 and the runtime observes the machine as exited

#### Scenario: Termination
- **WHEN** the runtime terminates the machine
- **THEN** the helper process is gone and no VM it created remains

#### Scenario: Runtime killed
- **WHEN** the process that started the helper is killed with SIGKILL
- **THEN** the helper stops its VM and exits by itself

#### Scenario: Missing entitlement
- **WHEN** the helper lacks the virtualization entitlement
- **THEN** it exits non-zero reporting that the framework refused to start and start fails with that diagnostic

### Requirement: Raw copy-on-write disks
The VZ backend SHALL use raw disk images. It SHALL create each workspace overlay as an independent copy-on-write clone of a raw base, made with the file system's clone call (`clonefile(2)`), and SHALL export a standalone image as an independent clone of the overlay. If cloning is not possible it SHALL fail with the underlying error and SHALL NOT fall back to a full copy. It SHALL NOT modify its base.

#### Scenario: Independent overlays
- **WHEN** two overlays are cloned from one base and one is modified
- **THEN** the other and the base are unchanged

#### Scenario: Clone not supported
- **WHEN** the base and the instance directory cannot share a clone
- **THEN** preparation fails with the clone call's error, creates no overlay and never replaces an existing file

#### Scenario: Standalone export
- **WHEN** a finished overlay is published as a standalone image
- **THEN** the image does not depend on the overlay or the base and removing either leaves it intact

### Requirement: Disk files and cache identity follow the backend
Disk file names SHALL derive from the backend's disk format. The OCI cache key SHALL include the guest platform and disk format, so entries prepared for different backends or platforms never alias, and an entry from before this change SHALL NOT match.

#### Scenario: Different backends
- **WHEN** the same OCI layout is prepared for QEMU and for VZ in one cache directory
- **THEN** each gets its own entry with its own format and neither reuses the other's

### Requirement: Declared capabilities are truthful
The VZ backend SHALL declare its single guest platform (Linux aarch64 or macOS aarch64). It SHALL declare user-mode networking and host forwarding only for a Linux guest and only when the host has its network helper. Any other request for networking or host forwards SHALL fail before any instance resource is created, naming the backend and the missing capability.

#### Scenario: Network requested
- **WHEN** a workspace requests networking or host forwards on VZ for a macOS guest, or without the network helper
- **THEN** start fails naming `vz` and the missing capability and no instance directory exists afterwards

#### Scenario: Conformance skip
- **WHEN** the conformance suite runs against VZ without the network helper
- **THEN** network and forwarding cases are reported as skipped with the missing capability

#### Scenario: Conformance with networking
- **WHEN** the conformance suite runs against VZ with a Linux guest and the network helper
- **THEN** the network and forwarding cases run and are not skipped

### Requirement: Explicit non-support of unproven features
Documentation and capability declarations SHALL NOT claim for VZ: networking, state save or restore, a minimum macOS version, performance, or any security property, until each is established by a documented run on Apple Silicon. The macOS guest SHALL be claimed only as the `macos-guest` capability bounds it.

#### Scenario: Documentation review
- **WHEN** the VZ backend documentation is read
- **THEN** it lists exactly which scenarios were run on which macOS version and hardware and states that everything else is untested

### Requirement: Backend conformance on VZ
The VZ backend SHALL be registered for the shared conformance suite and be selectable with `NESTLET_TEST_BACKEND=vz`, with the macOS guest selected by naming a bundle in the test environment. It SHALL be treated as supported only when every lifecycle case and every guest case for its declared capabilities pass on macOS aarch64 with fixtures of the selected guest.

#### Scenario: Default test command
- **WHEN** the default workspace tests run on a host without macOS or a Mac
- **THEN** lifecycle cases run against the hardware-free test backend and no VZ guest case runs

#### Scenario: VZ guest tier
- **WHEN** the guest tier is run with `NESTLET_TEST_BACKEND=vz` on Apple Silicon with the helper and the fixtures of the selected guest
- **THEN** results name the backend, guest, host, macOS version and fixtures and make no claim for any other backend or guest

### Requirement: macOS host support for runtime and images
The runtime and image crates SHALL build and run on macOS aarch64 without reading Linux-only host paths or calling Linux-only host interfaces. On a platform without fs-verity, cache entries SHALL be verified by whole-disk hash on every reuse; publication SHALL remain atomic and no-clobber.

#### Scenario: Concurrent cache publication
- **WHEN** two preparations publish the same cache key on macOS
- **THEN** exactly one entry is published, neither exposes a partial result and the loser removes only its own staging files

#### Scenario: Damaged entry without fs-verity
- **WHEN** a cached disk no longer matches its record on a host without fs-verity
- **THEN** reuse fails and the entry is neither modified nor replaced
