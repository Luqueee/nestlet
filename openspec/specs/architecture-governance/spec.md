# architecture-governance Specification

## Purpose

Make the workspace's ownership and dependency boundaries explicit and checkable, with actionable diagnostics and narrowly reviewed exceptions. The checks describe their analysis limits and do not claim to establish a security boundary.

## Requirements

### Requirement: Workspace inventory and ownership
The architecture check SHALL derive the actual workspace member inventory from Cargo metadata and require every member to have exactly one registered architectural classification and an accountable owner. The policy SHALL identify the member unambiguously and reject stale registrations and conflicting assignments.

#### Scenario: Registered workspace
- **WHEN** Cargo metadata identifies workspace members and each has one matching classification and owner
- **THEN** the inventory check accepts the registrations

#### Scenario: Inventory differs from policy
- **WHEN** a workspace member is unregistered, ambiguously registered, or has no owner, or a registration has no corresponding member
- **THEN** the check fails and identifies the affected member or registration

### Requirement: Deny-by-default dependency boundaries
The architecture policy SHALL define the allowed dependency relationships between registered components and deny every analyzed relationship not explicitly allowed or covered by an approved exception. The check SHALL evaluate dependency kinds and configurations within its documented analysis scope against actual Cargo metadata, rather than relying solely on declared policy.

#### Scenario: Explicitly allowed dependency
- **WHEN** an analyzed workspace dependency matches an allowed relationship
- **THEN** the check accepts that relationship

#### Scenario: Dependency not allowed
- **WHEN** an analyzed workspace dependency has no applicable permission or approved exception
- **THEN** the check fails and identifies the source, target, and relevant dependency context

### Requirement: Analysis scope and failure behavior
The architecture check SHALL document which Cargo dependency kinds, targets, features, configurations, and relationship types it analyzes, along with known blind spots and prerequisites. It SHALL fail closed when it cannot obtain or interpret required metadata or policy, or cannot complete an analysis it claims to perform. A successful check SHALL mean only that the documented analysis passed, not that unexamined behavior or security properties are guaranteed.

#### Scenario: Required analysis cannot complete
- **WHEN** Cargo metadata is unavailable or invalid, policy is malformed, or a required analysis fails
- **THEN** the check reports the failure and exits unsuccessfully instead of reporting compliance

#### Scenario: Relationship outside analysis scope
- **WHEN** a relationship or configuration is outside the documented analysis scope
- **THEN** the published limitations identify that gap and a passing result does not claim it was verified

### Requirement: Actionable deterministic diagnostics
For identical inputs and tool versions, the check SHALL produce diagnostics in a deterministic order with stable rule identifiers and equivalent human-readable and machine-readable information. Each finding SHALL identify its severity, affected subject, reason, and actionable remediation or relevant policy context; locations SHALL be provided when reliably available. The machine-readable output SHALL distinguish policy violations from analysis errors and expose a non-success outcome for either.

#### Scenario: Repeated violation
- **WHEN** the same invalid policy or dependency is checked repeatedly with identical inputs and tool versions
- **THEN** both output formats identify the same finding with the same rule identifier and deterministic ordering

#### Scenario: Analysis error
- **WHEN** an analysis prerequisite fails
- **THEN** both output formats identify it as an analysis error rather than a compliant result

### Requirement: Specific human-approved exceptions
An exception SHALL identify the exact rule and affected dependency or other subject, state a reason, and include a review or expiry condition. The local check SHALL validate its structure and applicability and report that human review remains pending; an exception record alone SHALL NOT constitute approval. The check SHALL reject malformed, expired, overly broad, or unused exceptions and suppress only the specific finding covered by an applicable exception.

#### Scenario: Matching exception awaiting review
- **WHEN** a finding exactly matches a structurally valid, current exception
- **THEN** the local check identifies the excepted finding and reports that human review remains pending

### Requirement: Exception approval at integration
Integration SHALL require verifiable evidence of actual human approval from the review platform when one is configured, and SHALL fail closed when that evidence is unavailable or missing. Local acceptance SHALL NOT constitute approval.

#### Scenario: Missing approval or overly broad exception
- **WHEN** integration lacks verifiable human approval or an exception attempts to cover unrelated findings
- **THEN** integration fails and does not treat the affected violations as approved

#### Scenario: Stale exception
- **WHEN** an exception has expired or matches no current finding in its declared analysis scope
- **THEN** the check fails and identifies the exception for review or removal

### Requirement: Evidence-backed architecture analysis
Before adopting an architecture analyzer, the project SHALL compare mature existing tools, including arch-lint, against representative Rust workspace cases and document the evidence, selected coverage, and limitations. Any additional project-specific check SHALL address an evidenced gap rather than assuming an external tool detects it.

#### Scenario: Tool cannot detect a required case
- **WHEN** evaluation shows a candidate analyzer misses a required representative case
- **THEN** the gap is recorded and that analyzer alone is not represented as satisfying the case

### Requirement: Policy checks are tested
Architecture checks SHALL have reproducible positive and negative tests for inventory, allowed and forbidden relationships, diagnostics, analysis failures, and exception handling. Tests SHALL exercise observable outcomes rather than assert unimplemented semantic coverage.

#### Scenario: Boundary regression
- **WHEN** a test fixture introduces a forbidden dependency or unregistered member
- **THEN** the check fails with the corresponding stable diagnostic

#### Scenario: Valid and invalid exceptions
- **WHEN** fixtures exercise a matching exception and expired, broad, malformed, or unused exceptions
- **THEN** the local check reports review pending for the matching exception and fails for invalid exceptions; simulated review evidence tests integration behavior without claiming actual human approval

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
