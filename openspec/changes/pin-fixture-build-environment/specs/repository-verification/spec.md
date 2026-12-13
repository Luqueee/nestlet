## ADDED Requirements

### Requirement: Real-guest fixtures build in a fixed environment
The guest `/init` of the readiness fixture SHALL be built in a build environment fixed by an immutable digest, and the build SHALL record that digest and the tool versions with the fixture. The fixture's kernel and disk pins SHALL remain verified.

#### Scenario: Build on a different host
- **WHEN** the fixture is built on hosts with different compilers or C libraries
- **THEN** the `/init` comes from the same fixed environment and does not depend on the host toolchain

#### Scenario: Provenance recorded
- **WHEN** a fixture build completes
- **THEN** its output records the builder digest and tool versions beside the checksums

### Requirement: Real-guest fixtures boot on a baseline CPU
The fixture build SHALL fail unless the built guest reaches readiness on a baseline x86-64 CPU model without accelerator-specific features.

#### Scenario: Init needs an unavailable instruction set
- **WHEN** the built `/init` executes an instruction the baseline CPU lacks
- **THEN** the build fails and reports that the guest did not reach readiness

#### Scenario: Portable init
- **WHEN** the built guest sends the readiness message on the baseline CPU model
- **THEN** the portability check passes and the report names the CPU model used
