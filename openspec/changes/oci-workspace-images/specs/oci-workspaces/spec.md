# Spec Delta

## Purpose

Define preparation and use of local OCI image filesystems in independently writable Nestlet workspaces while preserving the separately controlled guest and reporting failures truthfully.

## ADDED Requirements

### Requirement: Offline local OCI input and guest selection
The system SHALL accept a self-contained local OCI image layout and select a Linux/amd64 image for the guest independently of host architecture. It SHALL NOT fetch network content. Registry references, tags and authentication are not supported by this slice.

#### Scenario: Offline layout
- **WHEN** a complete local layout containing a Linux/amd64 image is prepared without internet access
- **THEN** preparation succeeds without contacting a registry and selects that image for the controlled guest

### Requirement: Verify image inputs
The system SHALL verify the selected manifest, configuration and layer descriptors and content digests before using them. Missing content, malformed descriptors, unsupported media types and incompatible or ambiguous platform selection SHALL fail with actionable context without publishing or using a partial image.

#### Scenario: Invalid or incompatible input
- **WHEN** a required blob is absent, malformed, has a digest mismatch, or no unambiguous supported Linux/amd64 image exists
- **THEN** preparation reports the relevant failure and does not publish or use a partial image

### Requirement: Ordered image layer materialization
The system SHALL apply verified layers in manifest order, including OCI whiteout and opaque-directory semantics, to form the image filesystem.

#### Scenario: Whiteout removes lower-layer content
- **WHEN** a later layer whiteouts a file present in an earlier layer
- **THEN** the resulting workspace filesystem does not contain that file while unrelated lower-layer files remain

### Requirement: Bounded untrusted image processing
Processing untrusted layouts SHALL reject unsafe paths, links or unsupported filesystem entries that could escape or affect paths outside the designated staging area, and SHALL apply documented resource limits to compressed and expanded content and entries. It SHALL report limit and validation failures and not publish partial results. These controls do not establish an approved security boundary.

#### Scenario: Unsafe or oversized layer
- **WHEN** an archive contains traversal, an escaping symlink or hard link, an unsupported dangerous entry, or exceeds a documented limit
- **THEN** preparation fails without writing outside its staging area or publishing that result

### Requirement: Immutable shared cache publication
Verified materialized images SHALL be shared immutably by selected image digest, guest platform and transformation version. Publication SHALL be atomic and no-clobber under concurrent preparation; validation SHALL NOT overwrite a preexisting cache entry. A failed or losing preparation SHALL remove only its own staging resources.

#### Scenario: Concurrent preparation
- **WHEN** two preparations use the same verified image concurrently
- **THEN** they use one complete published result or equivalent independently verified result without replacing an existing entry or exposing a partial result

### Requirement: Independent workspace resources
Each workspace SHALL have independent writable instance resources. Stopping an instance SHALL NOT delete shared cached data, another instance, or the source layout; cleanup failures SHALL be reported and not represented as success.

#### Scenario: Independent instances and reuse
- **WHEN** two workspaces use the same cached image and one modifies its filesystem and stops
- **THEN** the other retains its own original view and remains usable, the source and shared cache remain intact, and a later workspace can reuse that cache

#### Scenario: Failed preparation or cleanup
- **WHEN** preparation or instance cleanup fails
- **THEN** the primary error and any cleanup failure are reported and only resources owned by that attempt are eligible for removal

### Requirement: Separate controlled guest and image commands
The controlled Linux guest and Nestlet agent SHALL remain separate from the OCI root filesystem; the image SHALL NOT be treated as a boot image. Preparing or starting an image-backed workspace SHALL NOT run its OCI ENTRYPOINT or CMD. Guest control readiness does not establish application readiness.

#### Scenario: No automatic image command
- **WHEN** an image declares ENTRYPOINT and CMD and a workspace is prepared or started without a process request
- **THEN** neither image command is started

### Requirement: Explicit workspace execution
An explicitly requested workspace process SHALL execute against that workspace filesystem with its requested argv, using image environment, working directory and user defaults unless explicitly overridden by the caller. It SHALL use the guest control process and log lifecycle, including truthful failure and uncertain outcomes.

#### Scenario: Explicit process context and output
- **WHEN** a caller explicitly starts a workspace executable with arguments, environment, working directory and user
- **THEN** the process observes that context within its workspace and its stdout, stderr and termination are delivered using the guest process contract

#### Scenario: Image defaults and explicit overrides
- **WHEN** an image declares environment, working directory or user defaults and a caller explicitly overrides some of them
- **THEN** the process uses each explicit value in preference to the corresponding image default, preserving unrelated image environment values

#### Scenario: Unavailable execution context
- **WHEN** the requested executable, working directory or user cannot be established
- **THEN** the start fails with context rather than reporting a successful start

### Requirement: Reproducible offline real-guest verification
The implementation SHALL provide a reproducible self-contained two-layer local OCI fixture and an opt-in real-guest verification using paths to documented fixture and guest snapshots, their provenance and integrity information. The test SHALL require no internet or remote origin for these inputs and SHALL report missing prerequisites as failures.

#### Scenario: Missing prerequisites
- **WHEN** a required local fixture, guest snapshot or host capability is absent
- **THEN** verification reports the missing input or capability rather than a pass

### Requirement: Real-guest slice coverage
The real-guest verification SHALL exercise an explicit command with environment, cwd and user, stdout/stderr, a guest API, network access, two simultaneous workspaces, cache reuse, isolation and cleanup. The implementation's verification SHALL cover whiteouts, bad digest, malformed input, platform mismatch, unsafe paths and links, limits and concurrent publication.

#### Scenario: Complete real-guest verification
- **WHEN** all documented local fixtures and host prerequisites are available and the opt-in verification runs offline
- **THEN** both guests execute the requested workloads, logs and network/API responses are observed, reuse and isolation are demonstrated, and owned cleanup is confirmed

### Requirement: Truthful verification scope
Reports SHALL identify actual host and fixture scope and SHALL NOT claim security approval, platform support, registry support or a stable public API from these tests.

#### Scenario: Reporting a real-guest result
- **WHEN** verification results are reported
- **THEN** the report identifies the actual host and fixture scope without claiming security approval, platform support, registry support or a stable public API from those tests
