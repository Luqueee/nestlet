# machine-images Specification

## Purpose

Let a developer produce, import, inspect, export and reuse OCI images locally from the TypeScript SDK, and commit a machine's filesystem as an image, without weakening the isolation, offline defaults or digest verification of existing workspaces. This is a proposal; no behavior is claimed as supported until a backend advertises the corresponding capability and passes conformance.

## Requirements

### Requirement: Fluent image builds
The SDK SHALL provide `Image.from(base)` with `run`, `env`, `workdir` and `copy` steps and `build(tag)`. Building SHALL validate the whole plan before any host work, execute steps in order, produce one layer per filesystem-changing step, and resolve to an image reference carrying the tag and the content digest of the result. A step SHALL NOT affect the base image or any previously built image.

#### Scenario: Build with ordered steps
- **WHEN** a caller builds `Image.from(base).run(cmd).env(vars).workdir(dir).copy(src, dest)` with tag `app:1`
- **THEN** the steps execute in the declared order, and the resulting image resolves under `app:1` with its digest and the base image unchanged

#### Scenario: Invalid plan
- **WHEN** a plan has an unknown base reference, an empty command, a relative workdir where an absolute one is required, or a copy source outside the build context
- **THEN** the build fails with a validation error before any build work starts and no image or tag is created

#### Scenario: Reproducible reference
- **WHEN** a build succeeds
- **THEN** the returned reference identifies the image by digest so that a later machine started from it uses exactly that content even if the tag is later moved

### Requirement: Dockerfile builds
The SDK SHALL provide `Image.dockerfile(path)` with `build(tag)`. The build SHALL use the same engine, isolation, network policy, cache, failure and cleanup rules as fluent builds. Unsupported instructions or features SHALL be rejected with an error naming them rather than ignored.

#### Scenario: Dockerfile build
- **WHEN** a caller builds a valid Dockerfile with tag `app:2`
- **THEN** the result is a local catalog image with that tag and a digest

#### Scenario: Unsupported instruction
- **WHEN** the Dockerfile uses an instruction or flag the engine does not support
- **THEN** the build fails identifying the instruction and line, and nothing is tagged

#### Scenario: Context boundary
- **WHEN** the Dockerfile references a path outside its build context
- **THEN** the build fails and no host file outside the context is read into the image

### Requirement: Isolated build engine
Builds SHALL run in BuildKit confined to a host-managed isolated environment that is separate from user workspaces and from the host's other container tooling. A build SHALL NOT be able to reach host files other than the declared build context, host credentials, user volumes, other builds' state or other workspaces. The host SHALL advertise build support as a capability and fail requests clearly when the engine is unavailable.

#### Scenario: Engine unavailable
- **WHEN** a build is requested and the host lacks BuildKit or the isolated environment
- **THEN** the request fails with an unsupported-capability error and no partial image is registered

#### Scenario: No host access beyond context
- **WHEN** a build step reads a host path that is not part of the build context
- **THEN** the path is absent from the build environment

#### Scenario: Concurrent builds
- **WHEN** two builds run at once
- **THEN** neither can observe or alter the other's intermediate filesystem

### Requirement: Explicit build network
Build steps SHALL have no network by default. A caller SHALL opt in per build to a named build network mode that the host has approved, and the host SHALL report the mode actually applied. Enabling network access for a build SHALL NOT change the network configuration of any workspace or machine.

#### Scenario: Default offline build
- **WHEN** a `run` step attempts to reach a remote address in a build with no network option
- **THEN** the connection fails and the build step fails

#### Scenario: Approved network build
- **WHEN** a caller requests an approved build network mode
- **THEN** steps can reach the network permitted by that mode and the build result records the mode used

#### Scenario: Unapproved mode
- **WHEN** a caller requests a network mode the host has not approved
- **THEN** the build is rejected before execution

### Requirement: Verified local OCI catalog
The host SHALL keep a local OCI image catalog in which every entry is pinned by content digest and verified on import, pull, load and build completion: manifest, config and layer digests and sizes SHALL match and layer extraction SHALL reject unsafe paths and links. A tag SHALL be a mutable pointer to a digest; execution SHALL resolve to the digest and never to unverified content. An entry that fails verification SHALL NOT be added or tagged.

#### Scenario: Digest mismatch
- **WHEN** an imported archive or pulled layer does not match its recorded digest
- **THEN** the operation fails, nothing is added to the catalog and prior entries are unchanged

#### Scenario: Pinned reference
- **WHEN** a caller references an image by digest
- **THEN** the exact content with that digest is used regardless of tags

#### Scenario: Moved tag
- **WHEN** a tag is rebuilt to a new digest
- **THEN** machines already started keep their original digest and the old content remains until removed or pruned

#### Scenario: Unsafe archive entry
- **WHEN** a layer contains a path that escapes the root or a link that resolves outside it
- **THEN** verification fails and the image is rejected

### Requirement: Catalog operations
`pull` SHALL verify and pin images from registries the host's policy permits only (by default Docker Hub). `list` and `inspect` SHALL report tags, digest, size, creation time and platform; `inspect` SHALL include layers and config. `load` and `save` SHALL exchange OCI layout archives. `remove` SHALL reject deleting content pinned by machines, builds or checkpoints but allow untagging. `prune` SHALL free only unreferenced content and report reclaimed bytes.

#### Scenario: Pull and inspect
- **WHEN** a caller pulls a permitted reference and inspects it
- **THEN** inspect reports the resolved digest, platform and layers, and the catalog contains the verified image

#### Scenario: Pull from unpermitted registry
- **WHEN** a caller pulls from a registry the host does not permit
- **THEN** the pull is rejected before any network access

#### Scenario: Save and load round trip
- **WHEN** a caller saves an image and loads the archive on a host
- **THEN** the loaded image has the same digest and passes verification

#### Scenario: Remove referenced image
- **WHEN** a caller removes an image that a running machine or checkpoint uses
- **THEN** removal fails identifying the reference and the image remains

#### Scenario: Prune
- **WHEN** a caller prunes the catalog
- **THEN** unreferenced images, layers and cache are removed, referenced content is retained and the reclaimed size is reported

### Requirement: Build cache
The host SHALL cache verified results by parent state digest, target platform, step definition, environment, copied content and metadata, and network mode. A hit SHALL reuse the recorded digest; a changed key SHALL invalidate that step and dependent steps. Remote content can change without a key change. A caller SHALL be able to disable reuse for a build. Cache entries SHALL be isolated from workspaces and reclaimable by `prune`.

#### Scenario: Cache hit
- **WHEN** a build is repeated with identical inputs
- **THEN** unchanged steps are reused and the result has the same digest

#### Scenario: Input change
- **WHEN** the content of a copied file changes
- **THEN** the copy step and every later step rebuild while earlier steps are reused

#### Scenario: Cache disabled
- **WHEN** a build disables the cache
- **THEN** every step executes

### Requirement: Build failure and cleanup
A failed, cancelled or timed-out build SHALL leave no tagged image and no running build processes, and SHALL release its isolated environment and temporary storage. The error SHALL identify the failing step and include its bounded output and exit status. Completed steps MAY remain in the cache and SHALL remain verified. Cancelling the caller's request SHALL cancel the build.

#### Scenario: Failing step
- **WHEN** a `run` step exits non-zero
- **THEN** the build fails naming that step with its exit status and output, and the tag is unchanged

#### Scenario: Cancellation
- **WHEN** the caller aborts a build in progress
- **THEN** build processes stop, temporary storage is released and no partial image is tagged

#### Scenario: Host restart during build
- **WHEN** the host restarts while a build was in progress
- **THEN** on startup the abandoned build state is removed and no partial image appears in the catalog

### Requirement: Commit a machine as an image
`vm.commit(tag)` SHALL publish a verified layer over the pinned source image from a consistent view of the root filesystem, preserving additions, modifications and deletions. It SHALL exclude RAM, processes, mounted volumes, runtime credential mounts and injected network configuration and leave the machine usable.

#### Scenario: Commit installed packages
- **WHEN** a caller installs packages in a machine and commits tag `base:1`
- **THEN** a machine started from `base:1` has the packages and starts from a fresh boot without the original machine's processes or memory

#### Scenario: Original machine remains usable
- **WHEN** a commit completes
- **THEN** the original machine continues running and its state is unchanged

#### Scenario: Commit failure
- **WHEN** the commit fails, such as when storage is exhausted
- **THEN** no image or tag is created and the machine remains usable

### Requirement: Exclusions from images
The SDK SHALL exclude ignored files before context transfer. Registry credentials SHALL remain outside build steps, layers, logs and errors. Commit SHALL exclude runtime-provided mounts. Documentation SHALL warn that caller-supplied environment values, build output and files copied into the writable root may contain sensitive data and are not automatically sanitized.

#### Scenario: Volume excluded
- **WHEN** a machine has a volume mounted at `/data` and is committed
- **THEN** the image contains no file from the volume

#### Scenario: Secret excluded
- **WHEN** the registry requires authentication during a pull followed by a build
- **THEN** the registry credential is absent from the build environment, resulting image and diagnostics

#### Scenario: Ignored context file
- **WHEN** the build context contains a file matched by the supplied ignore rules and a `copy` step names it
- **THEN** the build fails or omits it according to the ignore rules and the file is not in the image

### Requirement: Host-scoped image handles
Image references returned by the SDK SHALL be handles scoped to the host that issued them, carrying the host identity and digest. A handle SHALL be rejected by any other host or connection to a different host, and SHALL NOT be interpreted as a filesystem path or a registry name.

#### Scenario: Handle used on another host
- **WHEN** a handle issued by host A is presented to host B
- **THEN** host B rejects it as unknown without revealing whether the digest exists there

#### Scenario: Same host reuse
- **WHEN** a handle is presented again to its issuing host
- **THEN** it resolves to the same digest while the image exists

### Requirement: Image operations are negotiated and isolated
Image operations SHALL be separate operations negotiated by capability, and a host without them SHALL answer unsupported and keep serving its other operations. Builds and catalog operations SHALL NOT start, alter or delay running machines beyond bounded resource contention reported by the host.

#### Scenario: Host without image operations
- **WHEN** a client calls an image operation on a host that does not advertise it
- **THEN** the call fails with an unsupported-capability error and existing operations continue

#### Scenario: Build during running machine
- **WHEN** a build runs while machines are active
- **THEN** the machines keep their network and filesystem unchanged

### Requirement: Default registry policy
A host with no `registries` configuration SHALL permit pulls from Docker Hub (`docker.io`) anonymously. A `registries` list SHALL replace that default entirely: only the listed registries are permitted, and an empty list turns pulling off. The documentation SHALL state that the default lets processes of the host's user make the host download and run public images, and how to restrict it.

#### Scenario: Default pull
- **WHEN** no registries are configured and a caller pulls `alpine`
- **THEN** the host contacts Docker Hub and adds the verified image to the catalog

#### Scenario: Operator restricts registries
- **WHEN** the configuration lists only `registry.example.com`
- **THEN** a pull from Docker Hub is rejected before any network access

#### Scenario: Pulling off
- **WHEN** the configuration sets `registries` to an empty list
- **THEN** every pull is rejected before any network access and images can only be loaded or built

### Requirement: Docker-style reference normalization
The host SHALL normalize image references like Docker before lookup, pull and pinning: a name without a registry host uses `docker.io`, a single-component Docker Hub name uses the `library/` namespace, a missing tag and digest means `latest`, and a first component containing a dot or colon or equal to `localhost` is a registry host. A digest in the reference SHALL be preserved and verified.

#### Scenario: Short name
- **WHEN** a caller references `alpine`
- **THEN** it resolves to `docker.io/library/alpine:latest`

#### Scenario: User namespace
- **WHEN** a caller references `acme/app:1.2`
- **THEN** it resolves to `docker.io/acme/app:1.2`

#### Scenario: Explicit registry
- **WHEN** a caller references `registry.example.com:5000/team/app`
- **THEN** the host treats `registry.example.com:5000` as the registry and `latest` as the tag

### Requirement: Missing image is pulled on machine start
Starting a machine from an image reference that is not in the catalog SHALL pull it first under the registry policy and the existing digest, layer and size verification, then continue with the digest pinned by that pull. A reference already in the catalog SHALL be used without contacting a registry. A failed or refused pull SHALL fail the start with the reason and create no machine and no catalog entry. Concurrent starts of the same missing reference SHALL share one pull.

#### Scenario: First start pulls
- **WHEN** a caller starts a machine from `alpine` that the catalog does not contain
- **THEN** the image is pulled and verified into the catalog and the machine starts from its digest

#### Scenario: Cached image
- **WHEN** a caller starts a machine from a reference already in the catalog
- **THEN** no registry is contacted and a moved remote tag is not followed

#### Scenario: Pull refused
- **WHEN** the reference's registry is not permitted or the pull fails verification
- **THEN** the start fails with the reason, no machine exists and the catalog is unchanged

#### Scenario: Concurrent first starts
- **WHEN** two callers start machines from the same missing reference at once
- **THEN** one pull runs and both machines start from the same digest

### Requirement: Preparation releases redundant data
Preparing a machine disk from an image SHALL reuse the image's stored layers instead of duplicating them, and SHALL release each intermediate file once no later step needs it. Reuse SHALL preserve layer verification and SHALL NOT let preparation modify a stored layer.

#### Scenario: Prepare a large image
- **WHEN** a host or embedded runtime prepares a disk from a pulled image
- **THEN** its storage holds one copy of each layer, and the packed preparation input is gone before the prepared disk is published

#### Scenario: Preparation fails
- **WHEN** preparation fails or is cancelled at any step
- **THEN** its intermediate files are released and the stored layers remain valid for another attempt

### Requirement: Refused pulls name the image
When a registry refuses a pull or has no such image, the failure SHALL carry the full image reference as structured metadata, and the SDK error message SHALL name it. For a refusal, the message SHALL say that the image does not exist or that the host has no access to it. The CLI SHALL print that reason. The SDKs SHALL NOT expose the text of the registry or of the host.

#### Scenario: Misspelled image
- **WHEN** a caller starts a machine from `app:latest` and Docker Hub refuses it
- **THEN** the message names `docker.io/library/app:latest` and says that it does not exist or that the host has no access to it

#### Scenario: Misspelled image in the CLI
- **WHEN** a caller uses `nestlet run app` and Docker Hub refuses the image
- **THEN** the CLI says that the image does not exist or that the host has no access to it, and exits nonzero

#### Scenario: Missing tag
- **WHEN** the registry has the repository but not the tag
- **THEN** the message names the reference and says that it does not exist

#### Scenario: Host that does not name the image
- **WHEN** the host sends the failure without the image reference
- **THEN** the SDK reports the same kind and code, and the message does not name an image
