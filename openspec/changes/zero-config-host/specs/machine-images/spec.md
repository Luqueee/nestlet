## MODIFIED Requirements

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

## ADDED Requirements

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
