## MODIFIED Requirements

### Requirement: Verify image inputs
The system SHALL verify the selected manifest, configuration and layer descriptors and content digests before using them. Missing content, malformed descriptors, unsupported media types and incompatible or ambiguous platform selection SHALL fail with actionable context without publishing or using a partial image. Content embedded in a descriptor SHALL be ignored in favor of the verified blob.

#### Scenario: Invalid or incompatible input
- **WHEN** a required blob is absent, malformed, has a digest mismatch, or no unambiguous supported Linux/amd64 image exists
- **THEN** preparation reports the relevant failure and does not publish or use a partial image

#### Scenario: Embedded config
- **WHEN** a manifest embeds a copy of its config in the descriptor, as Debian's does
- **THEN** the config blob is read and verified, and the embedded copy has no effect

### Requirement: Ordered image layer materialization
The system SHALL apply verified layers in manifest order, including OCI whiteout and opaque-directory semantics, to form the image filesystem. It SHALL ignore the file times that layers carry, and SHALL skip device nodes and FIFOs under `dev`, where the guest provides its own.

#### Scenario: Whiteout removes lower-layer content
- **WHEN** a later layer whiteouts a file present in an earlier layer
- **THEN** the resulting workspace filesystem does not contain that file while unrelated lower-layer files remain

#### Scenario: Distribution layer
- **WHEN** a layer has PAX times on its entries, or device nodes under `dev`
- **THEN** the image is prepared with its files and without those nodes

#### Scenario: Device node elsewhere
- **WHEN** a layer has a device node or a FIFO outside `dev`
- **THEN** preparation fails without publishing a result

### Requirement: Independent workspace resources
Each workspace SHALL have independent writable instance resources, on a disk of 16 GiB that takes host space only as it fills. Stopping an instance SHALL NOT delete shared cached data, another instance, or the source layout; cleanup failures SHALL be reported and not represented as success.

#### Scenario: Independent instances and reuse
- **WHEN** two workspaces use the same cached image and one modifies its filesystem and stops
- **THEN** the other retains its own original view and remains usable, the source and shared cache remain intact, and a later workspace can reuse that cache

#### Scenario: Failed preparation or cleanup
- **WHEN** preparation or instance cleanup fails
- **THEN** the primary error and any cleanup failure are reported and only resources owned by that attempt are eligible for removal

#### Scenario: Large image
- **WHEN** an image that unpacks to more than 1 GiB is started
- **THEN** it is prepared and its machine can still write files
