## MODIFIED Requirements

### Requirement: Ordered image layer materialization
The system SHALL apply verified layers in manifest order, including OCI whiteout and opaque-directory semantics, to form the image filesystem. It SHALL ignore the file times that layers carry, and SHALL skip device nodes and FIFOs under `dev`, where the guest provides its own. It SHALL keep the file capability of a regular file (revision 2 or 3) unchanged, and SHALL refuse every other extended attribute, naming it.

#### Scenario: Whiteout removes lower-layer content
- **WHEN** a later layer whiteouts a file present in an earlier layer
- **THEN** the resulting workspace filesystem does not contain that file while unrelated lower-layer files remain

#### Scenario: Distribution layer
- **WHEN** a layer has PAX times on its entries, or device nodes under `dev`
- **THEN** the image is prepared with its files and without those nodes

#### Scenario: Device node elsewhere
- **WHEN** a layer has a device node or a FIFO outside `dev`
- **THEN** preparation fails without publishing a result

#### Scenario: File capability
- **WHEN** a layer records `SCHILY.xattr.security.capability` for a regular file, and hard links name that file with the same value or without one
- **THEN** every name of the file carries that value after its ownership and mode are set, including a revision 3 root id; the kernel reads a value whose root id is the root of the reading user namespace as revision 2

#### Scenario: Replaced file with a capability
- **WHEN** a later layer puts a file without a capability at the path of one that has it, or whiteouts it
- **THEN** the lower capability is not carried over, while another hard link to the lower file keeps it

#### Scenario: Malformed capability
- **WHEN** a layer records a capability of another revision or length, twice for one entry, for an entry that is no file, or on a hard link whose target does not have it
- **THEN** preparation fails as malformed without publishing a result

#### Scenario: Other attribute
- **WHEN** a layer records any other extended attribute, whatever bytes its value has
- **THEN** preparation fails without publishing a result, and the error names the attribute

#### Scenario: Capability cannot be set
- **WHEN** the materializing process or the file system cannot set the capability
- **THEN** preparation fails with an error that names the file, instead of publishing it without the capability
