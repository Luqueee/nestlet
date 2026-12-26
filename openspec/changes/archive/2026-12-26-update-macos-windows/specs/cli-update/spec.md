## ADDED Requirements

### Requirement: Update on macOS and Windows
On macOS on Apple Silicon and on Windows x86-64, `nestlet update` SHALL follow the rules of this specification for an installation made by the installer, taking the archive of that system from releases that have it. It SHALL leave the layout the installer makes, keep the previous version, and set up again only a host that was already set up. A host that was stopped SHALL be stopped afterwards. Running it again SHALL finish a host still set to start another version.

#### Scenario: Update with a running host
- **WHEN** a user with a running host runs `nestlet update`, a newer version exists and the user accepts
- **THEN** the CLI, the running host and the host that starts at sign-in are at that version, and kept machines and their data remain

#### Scenario: Stopped host
- **WHEN** the host is set up and stopped
- **THEN** the update asks nothing, and the host is at the new version and stopped

#### Scenario: No host set up
- **WHEN** `nestlet daemon install` was never run
- **THEN** only the programs are updated and no host is set up or started

#### Scenario: Release without this system
- **WHEN** the newest release has no archive for this system
- **THEN** the command does not offer it

#### Scenario: Not installed by the installer
- **WHEN** the CLI was not installed by `install.sh` or `install.ps1`
- **THEN** the command fails naming the installer and changes nothing

#### Scenario: Host not updated
- **WHEN** the programs are replaced and `nestlet daemon install` fails
- **THEN** the command exits nonzero naming it, the previous version stays on disk and a second run finishes

## MODIFIED Requirements

### Requirement: Update from a branch
`nestlet update --branch NAME` SHALL install the newest successful build of that branch of the Nestlet repository for the CLI and the installed daemons, and remember it for later updates. It SHALL apply the same confirmation and state database rules as any update, and SHALL replace nothing unless the build is signed for that branch and commit. `--branch` and `--channel` SHALL be mutually exclusive. Branch builds are for Linux: macOS and Windows SHALL refuse `--branch`, naming the system.

#### Scenario: Install a branch
- **WHEN** a user runs `nestlet update --branch feat/x` and that branch has a build of commit 1a2b3c4d
- **THEN** `nestlet --version` prints a version ending in `+1a2b3c4d`, and the installed daemons run the same build

#### Scenario: Follow the branch
- **WHEN** the branch has a newer build and the user runs `nestlet update`
- **THEN** it installs that build

#### Scenario: Return to published versions
- **WHEN** a user on a branch build of 0.7.0 runs `nestlet update --channel stable` and 0.7.0 is the newest stable version
- **THEN** it installs the published 0.7.0, although the number is the same

#### Scenario: No build
- **WHEN** the branch does not exist, has no successful build or its build has expired
- **THEN** the command fails naming the branch and the reason, and changes nothing

#### Scenario: Signature of another origin
- **WHEN** the build is signed for another branch, commit or workflow
- **THEN** the command fails and changes nothing

#### Scenario: Higher state database
- **WHEN** the build uses a higher state database version than the installed one
- **THEN** the command warns that returning may be impossible and asks for confirmation, also when no daemon is running

#### Scenario: Branch on another system
- **WHEN** a user on macOS or Windows runs `nestlet update --branch feat/x`
- **THEN** the command fails naming the system and changes nothing
