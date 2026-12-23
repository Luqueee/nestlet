# Spec Delta

## MODIFIED Requirements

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
