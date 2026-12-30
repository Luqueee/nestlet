# oci-workspaces Specification

## Purpose

Define preparation and use of local OCI image filesystems in independently writable Nestlet workspaces while preserving the separately controlled guest and reporting failures truthfully.

## Requirements

### Requirement: Offline local OCI input and guest selection
The system SHALL accept a self-contained local OCI image layout and select a Linux image whose architecture is that of the guest platform the selected backend declares (`amd64` for Linux x86-64, `arm64` for Linux aarch64), independently of host architecture. It SHALL NOT fetch network content. Registry references, tags and authentication are not supported by this slice.

#### Scenario: Offline layout
- **WHEN** a complete local layout containing an image for the guest platform is prepared without internet access
- **THEN** preparation succeeds without contacting a registry and selects that image for the controlled guest

#### Scenario: Omitted platform
- **WHEN** a manifest descriptor omits its platform
- **THEN** selection uses its size- and digest-verified configuration within the aggregate request budget, rejecting incompatible or ambiguous results

#### Scenario: Layout for another architecture
- **WHEN** the layout contains only an image for an architecture other than the guest platform's
- **THEN** preparation fails naming the required platform and publishes nothing

### Requirement: Verify image inputs
The system SHALL verify the selected manifest, configuration and layer descriptors and content digests before using them. Missing content, malformed descriptors, unsupported media types and incompatible or ambiguous platform selection SHALL fail with actionable context without publishing or using a partial image. Content embedded in a descriptor SHALL be ignored in favor of the verified blob.

#### Scenario: Invalid or incompatible input
- **WHEN** a required blob is absent, malformed, has a digest mismatch, or no unambiguous supported Linux/amd64 image exists
- **THEN** preparation reports the relevant failure and does not publish or use a partial image

#### Scenario: Embedded config
- **WHEN** a manifest embeds a copy of its config in the descriptor, as Debian's does
- **THEN** the config blob is read and verified, and the embedded copy has no effect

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

### Requirement: Bounded untrusted image processing
Processing untrusted layouts SHALL reject unsafe paths, links or unsupported filesystem entries that could escape or affect paths outside the designated staging area, and SHALL apply documented resource limits to compressed and expanded content, individual files and entry counts. It SHALL report limit and validation failures and not publish partial results. These controls do not establish an approved security boundary.

#### Scenario: Unsafe or oversized layer
- **WHEN** an archive contains traversal, an escaping symlink or hard link, an unsupported dangerous entry, or exceeds a documented limit
- **THEN** preparation fails without writing outside its staging area or publishing that result

#### Scenario: Guest-rooted symlink
- **WHEN** an image symlink targets an absolute guest path
- **THEN** its stored relative equivalent resolves within the image, never through the host root, and escaping chains are rejected

### Requirement: Workspace permission policy
The materializer SHALL preserve directory sticky and setgid bits and reject setuid directories and sticky non-directories. It SHALL strip setuid and setgid from regular files and their hardlink modes. The workspace disk SHALL be mounted with `nosuid,nodev` during preparation and execution. The cache transformation version SHALL include permission policy `modes-v2`.

#### Scenario: Directory inheritance
- **WHEN** a layer defines directory modes `1777`, `2755` or `3775`
- **THEN** their modes and numeric ownership survive preparation or preparation fails

#### Scenario: Set-id executable
- **WHEN** an image contains regular files with modes `4755`, `2755` or `6755`
- **THEN** their resulting modes are `0755` without changing ordinary permissions or ownership

### Requirement: Minimal guest Linux environment
The agent SHALL enable guest loopback independently of external networking. Workspace processes SHALL have private mounts for a minimal `/dev` and a read-only, nosuid, nodev, noexec procfs with hidepid=2 that shows process and guest-wide entries. `/dev` SHALL hold no block device. The image SHALL be the root of that mount namespace. The agent SHALL reject unsafe mountpoints and setup failures before execution.

#### Scenario: Offline services
- **WHEN** a process starts without external networking
- **THEN** it can communicate on loopback and use `/dev/null`, `/dev/zero`, `/dev/full`, `/dev/random` and `/dev/urandom` without access to the guest disk devices via that directory

#### Scenario: Restricted process view
- **WHEN** a non-root workspace process reads `/proc`
- **THEN** its process information is available, the processes of other users stay hidden, and a write under `/proc` fails

#### Scenario: System information
- **WHEN** a workspace process reads `/proc/meminfo`, `/proc/cpuinfo`, `/proc/stat` or `/proc/mounts`
- **THEN** it gets the guest's values

#### Scenario: Shared memory, descriptors and terminals
- **WHEN** a workspace process creates a POSIX semaphore, opens `/dev/fd/0` or `/dev/stdout`, or opens a pseudo-terminal
- **THEN** each succeeds, also for a non-root user

#### Scenario: Mount lifecycle
- **WHEN** a workspace process exits and no descendants retain its mounts
- **THEN** the agent can unmount the workspace disk without exporting virtual filesystems

#### Scenario: Invalid mountpoint
- **WHEN** an image provides a symlink or non-directory at `/dev` or `/proc`
- **THEN** setup fails without following the entry or starting the workload

#### Scenario: Joining the mount namespace
- **WHEN** a privileged process joins the mount namespace of a workspace process, as `docker exec` and `nsenter` do
- **THEN** it sees the image's files, not those of the boot guest

### Requirement: Isolated foreground guest statistics
An explicit trusted-host opt-in MAY run the foreground command within a separate PID namespace with reduced capabilities. It SHALL preserve the required mount protections, hide the guest control agent, and prevent remounting or writing to procfs.

#### Scenario: Guest monitoring tools
- **WHEN** the trusted local host opts in for a compatible foreground workspace and the image has `htop` or `top` installed
- **THEN** the tool starts and reads guest CPU and memory statistics, while processes outside the workspace PID namespace remain invisible

#### Scenario: Guest procfs cannot be made writable
- **WHEN** a process in the opted-in view attempts to remount procfs or write guest kernel controls
- **THEN** the attempts fail and the boot guest control plane remains inaccessible through that view

### Requirement: Consumer-configurable processing limits
The system SHALL provide documented default processing limits and allow consumers to configure them programmatically. The default values are not yet decided. Limits SHALL be enforced for each preparation request, including when a filesystem quota also applies.

#### Scenario: Configured limits
- **WHEN** a consumer configures processing limits for a preparation request
- **THEN** the system applies those limits to that request and reports any exceeded limit without publishing a partial result

#### Scenario: Default limits
- **WHEN** a consumer does not configure processing limits
- **THEN** the system applies its documented defaults

### Requirement: Immutable shared cache publication
Verified materialized images SHALL be shared immutably by selected manifest digest, guest platform and transformation version. Publication SHALL be atomic and no-clobber under concurrent preparation; validation SHALL NOT overwrite a preexisting cache entry. A failed or losing preparation SHALL remove only its own staging resources. Automatic cache eviction SHALL be disabled by default; any optional garbage collection SHALL NOT remove a base used by active resources.

#### Scenario: Concurrent preparation
- **WHEN** two preparations use the same verified image concurrently
- **THEN** they use one complete published result or equivalent independently verified result without replacing an existing entry or exposing a partial result

#### Scenario: Removal by the owner
- **WHEN** the owner deletes the state directory holding published cache entries
- **THEN** the deletion succeeds without changing any permission first, because entry directories are owner-private and only their files are read-only

### Requirement: Verified cache reuse
Every reuse of a cached disk SHALL verify it against a record bound to its cache key, using a kernel-verified fs-verity digest when the entry was sealed and a whole-disk hash otherwise. An invalid entry SHALL be rejected without repair or replacement. Entries published by earlier versions (read-only directories) SHALL remain reusable.

#### Scenario: Damaged cache entry
- **WHEN** a cached disk, its record or its seal no longer matches the cache key
- **THEN** reuse fails with an error and the entry is neither modified nor replaced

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
- **WHEN** it is known that the requested executable, working directory or user cannot be established
- **THEN** the start reports failure with context rather than reporting a successful workload start

#### Scenario: Confirmed workload start
- **WHEN** the system has sufficient evidence that the explicitly requested workload started
- **THEN** it reports that start without claiming that the workload or its service is ready

#### Scenario: Uncertain start
- **WHEN** acknowledgement is lost or the available evidence cannot establish whether the requested workload started
- **THEN** the system reports an uncertain outcome rather than claiming either a successful workload start or a known failure

#### Scenario: Service availability
- **WHEN** a workspace process is reported started
- **THEN** service availability remains unconfirmed until checked separately

### Requirement: Workspace DNS fallback
When backend user-mode networking and a workspace disk are enabled, the runtime SHALL initialize the resolver the backend declares for its guest network once through a capable agent before allowing Nestlet process starts. An older agent SHALL NOT silently ignore an enabled fallback.

#### Scenario: Missing resolver on a networked workspace
- **WHEN** a networked workspace is initialized and its image has no `/etc/resolv.conf`
- **THEN** the agent creates a private resolver file with the backend-declared guest-reachable DNS address before allowing Nestlet processes to start

#### Scenario: Disconnected workspace
- **WHEN** networking is disabled
- **THEN** the agent does not create a resolver fallback or enable networking

#### Scenario: Workload removes the resolver
- **WHEN** a workload changes or removes the resolver after initialization
- **THEN** later process starts do not recreate or overwrite it

#### Scenario: Trusted-guest condition and exported overlay
- **WHEN** initialization runs in a trusted guest where no other actor moves the rootfs, resolved `/etc` or their ancestors
- **THEN** the guarantee applies, and an exported overlay MAY include the resulting file without establishing DNS or network availability

### Requirement: Safe resolver installation
Under the trusted-guest initialization condition, the agent SHALL preserve existing resolver entries, create a missing `/etc` and resolve its symlinks within the workspace root. Initialization SHALL fail without allowing Nestlet processes if it cannot avoid overwriting an entry or writing outside that root. No process SHALL observe a partial file during initialization.

#### Scenario: Existing resolver entry
- **WHEN** the image contains `/etc/resolv.conf`, including a valid or dangling symlink
- **THEN** the entry and its target remain unchanged

#### Scenario: Unsafe or unavailable resolver installation
- **WHEN** the resolver cannot be installed safely or the agent lacks the required capability
- **THEN** control initialization fails without overwriting existing entries or writing outside the workspace root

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

### Requirement: Container engines in x86-64 image machines
The x86-64 guest kernel SHALL provide what Docker Engine needs for overlay2 storage, bridge and overlay networks, published ports and cgroup v2 limits, without loadable modules. The guest asset build SHALL fail when one of these kernel options is not enabled. Nestlet SHALL NOT install, start or configure a container engine.

#### Scenario: Published port
- **WHEN** image root mounts `/sys`, cgroup v2 and a writable `/proc`, starts `dockerd` and runs a container with a port published on `127.0.0.1`
- **THEN** a process in the machine reaches the container through that port

#### Scenario: Resource limits
- **WHEN** a container runs with memory, CPU and PID limits
- **THEN** its cgroup carries them, and exceeding the memory limit ends the container

#### Scenario: Missing kernel option
- **WHEN** the kernel configuration drops one of the required options
- **THEN** the guest asset build fails
