# Spec Delta

## ADDED Requirements

### Requirement: Programs of a macOS or Windows host
On macOS and Windows a host SHALL run the programs of its own installation for every tool its configuration does not name, and SHALL NOT look for them in the search path.

#### Scenario: Another QEMU on the computer
- **WHEN** `PATH` has another QEMU and a Windows host starts without a configuration
- **THEN** the host uses the QEMU that came with it

## MODIFIED Requirements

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
