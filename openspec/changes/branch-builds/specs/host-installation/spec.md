# host-installation

## ADDED Requirements

### Requirement: Signed builds of each branch
Each push to a branch of the repository that changes the programs SHALL produce an archive of `nestlet` and `nestletd` built from that commit, with a build attestation for that branch, kept 30 days. It SHALL NOT create a tag, a release or a package. A branch whose guest files differ from those of its published version SHALL produce no build and say why.

#### Scenario: Push to a branch
- **WHEN** a commit that changes a crate is pushed to `feat/x`
- **THEN** a signed build of that commit exists, and the list of releases and tags is the same as before

#### Scenario: Changed guest files
- **WHEN** the branch changes `guest-assets.json` without a published version that carries those files
- **THEN** the run leaves no build and its summary gives that reason

### Requirement: Branch builds identify their commit
`nestlet --version` and `nestletd --version` of a branch build SHALL print the version followed by `+` and the first eight characters of its commit. Published versions SHALL print the version alone.

#### Scenario: Version of a branch build
- **WHEN** `nestlet --version` runs in a build of commit 1a2b3c4d5e at 0.7.0
- **THEN** it prints `nestlet 0.7.0+1a2b3c4d`

### Requirement: System installation from a branch build
`nestlet daemon install` of a branch build SHALL, before asking for sudo, verify the build of its own branch and commit in place of a release, and install the daemon from it.

#### Scenario: System daemon from a branch
- **WHEN** an unprivileged branch build runs `nestlet daemon install`
- **THEN** sudo only receives the verified archive of that commit

#### Scenario: Expired build
- **WHEN** the build of that commit no longer exists
- **THEN** it fails before asking for sudo and leaves the installed daemon as it was
