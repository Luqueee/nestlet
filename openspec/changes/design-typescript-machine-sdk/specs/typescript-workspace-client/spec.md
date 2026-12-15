# Spec Delta

## ADDED Requirements

### Requirement: Typed machine construction
`nestlet` SHALL export Machine, Image, SystemDisk, Network, Volume and Snapshot. Imports and builders SHALL perform no I/O. `Machine.start(image)` and `Machine.builder(name).image(image).start()` SHALL share defaults and validation for local tags and Image handles. Builders SHALL support cpus, memory, disk, network and mount. Start SHALL wait for guest control and configuration, not application readiness, without implicit pulls or image command execution.

#### Scenario: Equivalent minimal starts
- **WHEN** a caller uses either form for the same local image with no overrides
- **THEN** each gets a distinct controlled machine with the same resource defaults, no external NIC and the same pinned image digest

#### Scenario: Invalid plan
- **WHEN** a plan lacks both an image and a system disk, requests zero CPUs or supplies an invalid byte size
- **THEN** start fails before allocating a machine and identifies the offending field

### Requirement: Resource references and optional machine names
`Machine.start` and `.image` SHALL accept an Image or local tag/digest, `.system` a SystemDisk or generation ID, `.mount` a Volume or name/ID, `Machine.restore` a Snapshot or name/ID and `Machine.fork` a Machine or name/ID. Machine names SHALL be optional for builders, starts, forks and restores. Every new machine SHALL receive a unique ID regardless of name.

#### Scenario: Equivalent forms
- **WHEN** a caller uses a handle and then its corresponding identifier in each resource position
- **THEN** both select the same resource generation if unchanged, with the same authorization and validation

#### Scenario: Anonymous machines
- **WHEN** a caller starts two machines with `Machine.builder().image(image).start()` and forks one without options
- **THEN** all three are independently addressable by ID without supplying a name

#### Scenario: Wrong kind
- **WHEN** a caller supplies an Image object to fork or a Machine to restore
- **THEN** TypeScript rejects the call and untyped callers receive an invalid-reference error before allocation

### Requirement: Distinct system disk source
The builder SHALL accept exactly one of `image` and `system`. System machines SHALL support `seal` rather than `commit`. Successful seal SHALL leave the source stopped with a new private overlay required for any subsequent start. The SDK SHALL reject using an OCI handle as a boot disk or a disk generation as a memory checkpoint.

#### Scenario: Cold start from a sealed disk
- **WHEN** a caller uses `Machine.builder(name).system(await SystemDisk.open(id)).start()`
- **THEN** it starts a new server without restoring RAM or requiring an OCI tag

### Requirement: Commands and workspace files
A running machine SHALL expose `exec(argv)` for literal arguments and `exec(string)` for explicit guest shell execution, returning status, stdout and stderr separately. It SHALL distinguish nonzero exit from transport loss and bound time and output with observable limits. `files.read`, `files.write` and `files.upload` SHALL operate within the guest workspace, preserve binary contents and reject path escapes including symlink traversal. Only upload reads a caller-selected local source.

#### Scenario: Literal argument and exit status
- **WHEN** an argv command receives a shell metacharacter and exits 7 after writing both streams
- **THEN** the argument is not evaluated and the caller receives both streams and status 7

#### Scenario: File round trip
- **WHEN** the caller uploads or writes binary data and reads the destination
- **THEN** the bytes match and an attempted write through an escaping link fails without modifying its target

### Requirement: Owned machine lifecycle
A Machine SHALL expose its ID, state, `stop`, `start`, `restart`, `destroy` and async disposal. Stop SHALL retain the writable disk under the lease, restart SHALL preserve disk changes but not RAM, and destroy or async disposal SHALL release ephemeral resources without deleting durable resources. The SDK SHALL renew ownership while stopped or running and surface lease loss and incomplete cleanup.

#### Scenario: Restart and dispose
- **WHEN** a caller writes a file, restarts the machine and exits an `await using` scope exceptionally
- **THEN** the file survives restart and disposal attempts confirmed destruction even on that exceptional exit

#### Scenario: Terminal handle
- **WHEN** a caller destroys an already destroyed machine and then requests execution
- **THEN** destruction is idempotent and execution reports a terminal handle rather than starting another machine
