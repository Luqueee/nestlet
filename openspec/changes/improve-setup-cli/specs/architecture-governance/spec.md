# Spec Delta

## MODIFIED Requirements

### Requirement: The CLI is a client of the machines API
Anything the `nestlet` CLI does with machines SHALL be done through the `nestlet.machines.v1` gRPC API, so that the SDKs can do it too; the CLI SHALL NOT hold machine logic. Only installing the local host (`nestlet daemon install`) is exempt. The CLI's machine-facing modules SHALL use only the generated wire types and client and `install`, not host internals, and a test SHALL fail when they use anything else.

#### Scenario: Behavior the CLI needs from the host
- **WHEN** the CLI needs a decision the host can make, such as the image's default command
- **THEN** it asks the host through a field of the API that the SDKs can send too, instead of computing it locally

#### Scenario: Host installation is exempt
- **WHEN** `nestlet daemon install` installs the local host
- **THEN** it may use the runtime's internals, as `cli/setup.rs` and `cli/assets.rs` do

#### Scenario: CLI imports host internals
- **WHEN** a machine-facing CLI module uses a `crate::` path other than the generated wire module or `install`
- **THEN** the runtime's unit tests fail naming the file and the path
