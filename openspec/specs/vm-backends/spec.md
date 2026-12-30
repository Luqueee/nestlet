# vm-backends Specification

## Purpose

Define the contract between the workspace runtime and the VM backend that runs a guest: how a backend is selected and configured, what it declares, which checks happen before resources exist, and the lifecycle guarantees that hold for every backend.

## Requirements

### Requirement: Explicit backend selection
Host configuration MAY name the VM backend kind and its tool overrides in a dedicated section. A configuration that omits the section SHALL select QEMU on Linux x86-64, with tools resolved from the search path, QEMU on Windows x86-64, and VZ with a Linux guest on macOS aarch64. A configuration that names an unknown kind, or uses the former top-level QEMU tool keys, SHALL be rejected without reinterpretation, and no instance resource SHALL be created.

#### Scenario: Valid QEMU backend
- **WHEN** the host configuration names the QEMU backend with absolute tool overrides or none
- **THEN** the host resolves unset tools from the search path on Linux and uses that backend for every workspace

#### Scenario: Former tool keys
- **WHEN** the host configuration still sets the QEMU or `qemu-img` paths under the guest assets
- **THEN** the host rejects the configuration and starts nothing

#### Scenario: Unknown or missing backend
- **WHEN** the host configuration names a kind the host does not provide, or omits the backend section on a platform with no default backend
- **THEN** the host rejects the configuration and names the problem
- **AND** when the section is omitted on Linux x86-64 the host uses QEMU

#### Scenario: Default on macOS and Windows
- **WHEN** a host starts without a configuration on an Apple Silicon Mac or on Windows x86-64
- **THEN** it uses VZ or QEMU respectively

### Requirement: Declared capabilities gate start
A backend SHALL declare the guest platforms and the network features it supports. Before creating any instance resource, start SHALL reject a configuration the selected backend does not declare support for, naming the backend and the unsupported item.

#### Scenario: Unsupported guest platform
- **WHEN** a workspace requests a guest platform the backend does not declare
- **THEN** start fails naming the backend and platform and no instance directory, disk or socket exists afterwards

#### Scenario: Host forwards without support
- **WHEN** a workspace requests host TCP forwards and the backend does not declare host forwarding
- **THEN** start fails before creating any instance resource and names the missing capability

#### Scenario: Supported configuration
- **WHEN** a request uses only platforms and features the backend declares
- **THEN** start proceeds to preparation and launch

### Requirement: Explicit machine resources
A workspace SHALL start with the vCPU count and memory the caller sets, or 1 vCPU and 256 MiB when they are omitted. A zero vCPU count or zero memory SHALL be rejected before any instance resource is created.

#### Scenario: Defaults
- **WHEN** a caller sets neither vCPUs nor memory
- **THEN** the guest machine has 1 vCPU and 256 MiB, as before this capability

#### Scenario: Explicit resources
- **WHEN** a caller sets 2 vCPUs and 512 MiB
- **THEN** the backend is asked for a machine with exactly those values

#### Scenario: Zero resources
- **WHEN** a caller sets zero vCPUs or zero memory
- **THEN** start fails before creating any instance resource

### Requirement: Backend-independent lifecycle guarantees
Readiness, bounded termination, truthful cleanup, instance isolation and failure classification SHALL satisfy the workspace-lifecycle requirements for every backend. Backend output SHALL appear in failures only as diagnostics labelled with the backend name.

#### Scenario: Backend process exits before readiness
- **WHEN** the backend's VM process exits before the guest reports readiness
- **THEN** start fails with the exit context, includes its diagnostics labelled with the backend name, and attempts cleanup

#### Scenario: Backend cannot launch
- **WHEN** the backend cannot start its VM process
- **THEN** start reports the launch failure and the outcome of cleanup without returning a handle

### Requirement: QEMU backend preserves the existing guest machine
For an existing configuration the QEMU backend SHALL produce the same guest machine as before this capability: KVM acceleration, direct kernel boot with the supplied initramfs, a virtio root overlay, a second virtio overlay only with a workspace disk, a read-only virtio input disk only for OCI preparation, the Nestlet control port, and a NIC only when networking is requested.

#### Scenario: Default offline workspace
- **WHEN** a workspace starts with default resources and no network
- **THEN** the QEMU command has no NIC, 256 MiB, 1 vCPU, KVM acceleration and the control port

#### Scenario: Networking with forwards
- **WHEN** a workspace requests user-mode networking with host forwards
- **THEN** the QEMU command attaches one virtio NIC with exactly those loopback forwards

#### Scenario: Workspace and input disks
- **WHEN** a workspace starts with a workspace disk, or with an OCI input disk
- **THEN** the second overlay or the read-only input disk is attached as before, with commas in paths escaped

### Requirement: Boot description is checked by the backend
The machine description SHALL carry exactly one boot description: direct Linux boot (kernel, initramfs, command line), a macOS bundle or a bootable Linux system disk with a compatible firmware profile. The host SHALL derive it from the selected platform and source. A backend SHALL reject undeclared kinds before allocation, naming the backend and kind. The host SHALL NOT pass direct Linux boot fields to a macOS or system disk guest.

#### Scenario: Unsupported boot kind
- **WHEN** a macOS bundle boot is requested from the QEMU backend, or direct Linux boot from a VZ backend selecting the macOS guest
- **THEN** start fails naming the backend and boot kind and no instance directory, disk or socket exists afterwards

#### Scenario: Supported boot kind
- **WHEN** the description's boot kind is one the backend declares
- **THEN** start proceeds to preparation and launch with only that boot's fields

#### Scenario: Debian system disk
- **WHEN** a capable QEMU backend boots a supported Debian 13 system disk
- **THEN** firmware boots the guest bootloader from a private writable overlay without injecting the workspace kernel, initramfs or command line

#### Scenario: Ambiguous source
- **WHEN** a plan combines a system disk with direct kernel boot or an OCI workspace root
- **THEN** validation rejects the plan before any VM resources are acquired

### Requirement: Programs of a macOS or Windows host
On macOS and Windows a host SHALL run the programs of its own installation for every tool its configuration does not name, and SHALL NOT look for them in the search path.

#### Scenario: Another QEMU on the computer
- **WHEN** `PATH` has another QEMU and a Windows host starts without a configuration
- **THEN** the host uses the QEMU that came with it

### Requirement: Direct boots on Linux use the firmware of the guest assets
On a Linux host, `nestletd` and the engine of the SDKs SHALL start a direct Linux boot with the `qboot.rom` of the guest assets, checked in the same way and at the same moments as the guest kernel. They SHALL NOT fall back to another firmware.

#### Scenario: Image machine
- **WHEN** a Linux host starts an image machine, with an installed QEMU or with the engine of the SDKs
- **THEN** QEMU gets `qboot.rom` from the guest assets as its firmware

#### Scenario: System disk machine
- **WHEN** a Linux host starts a machine with a system disk
- **THEN** it boots with the OVMF firmware as before

#### Scenario: Firmware asset missing
- **WHEN** an installed host finds no directory with every guest asset, because `qboot.rom` is missing
- **THEN** it refuses to start, naming `nestlet daemon install`

#### Scenario: Firmware asset of an engine changed
- **WHEN** the digest of `qboot.rom` in an engine differs from the pinned one
- **THEN** the engine is refused and no machine starts with another firmware
