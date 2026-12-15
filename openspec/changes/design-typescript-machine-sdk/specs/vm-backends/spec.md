# Spec Delta

## MODIFIED Requirements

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
