## ADDED Requirements

### Requirement: Boot description is checked by the backend
The machine description SHALL carry exactly one boot description: direct Linux boot (kernel, initramfs, command line) or a macOS bundle. A backend SHALL reject a boot description it does not declare, naming the backend and the boot kind, before creating any instance resource. The host SHALL derive the boot description from the workspace's guest platform and SHALL NOT pass Linux boot fields to a macOS guest.

#### Scenario: Unsupported boot kind
- **WHEN** a macOS bundle boot is requested from the QEMU backend, or direct Linux boot from a VZ backend selecting the macOS guest
- **THEN** start fails naming the backend and boot kind and no instance directory, disk or socket exists afterwards

#### Scenario: Supported boot kind
- **WHEN** the description's boot kind is one the backend declares
- **THEN** start proceeds to preparation and launch with only that boot's fields
