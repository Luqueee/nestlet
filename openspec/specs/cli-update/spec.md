# cli-update Specification

## Purpose

Define how `nestlet update` replaces the installed CLI, `nestletd` and daemons with a published version or a branch build, what it asks before stopping machines, and how it avoids leaving a state database that the installed daemon cannot open.

## Requirements

### Requirement: Update the local installation
`nestlet update` SHALL install the newest version of the selected channel for `nestlet`, `nestletd` and every daemon installed on the machine, and refresh the completion scripts already installed. It SHALL replace nothing unless the release archive has the signature of the official release workflow for that version. It SHALL NOT edit shell startup files.

#### Scenario: Newer version available
- **WHEN** a user with the user daemon installed runs `nestlet update` and a newer version exists
- **THEN** `nestlet --version`, `nestletd --version` and the running daemon are at that version, and kept machines and their data remain

#### Scenario: Already up to date
- **WHEN** the CLI and the installed daemons are at the newest version
- **THEN** the command says so, exits 0 and restarts nothing

#### Scenario: Signature missing or invalid
- **WHEN** the archive has no valid signature for that version
- **THEN** the command fails and no installed file changes

#### Scenario: Directory without permission
- **WHEN** the user cannot write the directory that holds `nestlet`
- **THEN** the command fails before asking or changing anything, naming the directory

#### Scenario: GitHub does not answer
- **WHEN** the releases cannot be listed or the request limit is reached
- **THEN** the command fails naming the cause and changes nothing

### Requirement: Warn before stopping machines
Before replacing files, `nestlet update` SHALL ask for confirmation when a daemon it will restart is running, saying that its machines will stop. For a system daemon it SHALL say that this includes other users' machines. `--yes` SHALL answer the question.

#### Scenario: Answer no
- **WHEN** the user rejects the question
- **THEN** no file changes and the machines keep running

#### Scenario: Without a terminal
- **WHEN** the command would restart a running daemon, has no terminal and was not given `--yes`
- **THEN** it fails naming `--yes` and changes nothing

#### Scenario: Daemon not running
- **WHEN** no installed daemon is running
- **THEN** the update proceeds without a question and leaves no `nestletd` process running

### Requirement: Incomplete update can be finished
When the CLI is updated and a daemon is not, the command SHALL exit nonzero naming the daemon and the command that finishes the work. Running `nestlet update` again SHALL update a system daemon whose version differs from the CLI.

#### Scenario: Sudo is refused
- **WHEN** the CLI is replaced and the user cancels sudo for the system daemon
- **THEN** the command fails naming `nestlet daemon install`, and the new CLI still works with the old daemon

#### Scenario: Second run
- **WHEN** the user runs `nestlet update` after that failure
- **THEN** it updates the system daemon although the CLI is already current

#### Scenario: Interrupted between files
- **WHEN** the command is killed after replacing `nestletd` and before replacing `nestlet`
- **THEN** both files are complete and a second run finishes the update

### Requirement: Release channels
`nestlet update --channel stable|dev` SHALL select the channel and remember it for later updates; the default is `stable`. `stable` SHALL only offer versions `X.Y.Z`. `dev` SHALL offer the highest version among those and `X.Y.Z-dev.N`, where a development version is lower than its final version.

#### Scenario: Move to development versions
- **WHEN** a user at 0.7.0 runs `nestlet update --channel dev` and 0.7.1-dev.2 is the highest version
- **THEN** it installs 0.7.1-dev.2, and a later `nestlet update` stays on `dev`

#### Scenario: Final version on the development channel
- **WHEN** a user at 0.7.1-dev.2 on `dev` runs `nestlet update` after 0.7.1 is published
- **THEN** it installs 0.7.1 and the channel remains `dev`

#### Scenario: Stable ignores development versions
- **WHEN** a user on `stable` at 0.7.0 runs `nestlet update` and only 0.7.1-dev.2 is newer
- **THEN** it reports that it is up to date

#### Scenario: Unknown channel
- **WHEN** the channel is neither `stable` nor `dev`
- **THEN** the command fails naming both and changes nothing

### Requirement: Going back keeps the data usable
`nestlet update` SHALL install a lower version only when `--channel` is given. It SHALL refuse, before changing anything, a version whose daemon writes an older state database than the CLI or a daemon it would replace, or that cannot report which one it writes.

#### Scenario: Return to stable
- **WHEN** a user at 0.7.1-dev.2 runs `nestlet update --channel stable`, and the newest stable version is lower but uses the same database version
- **THEN** it installs the stable version, and kept machines start with their data

#### Scenario: Database is newer
- **WHEN** the stable version uses an older database than the installed one
- **THEN** the command fails naming both versions, changes nothing and keeps the current channel

#### Scenario: Installed version is ahead of its channel
- **WHEN** the installed version is higher than the newest one of the remembered channel and `--channel` is not given
- **THEN** the command keeps it and says how to go back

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

### Requirement: GitHub session for branch builds
Branch builds SHALL be downloaded with the token of `GH_TOKEN`, `GITHUB_TOKEN` or the `gh` program, in that order. The token SHALL only be sent to `api.github.com` and SHALL NOT be printed or stored. Published versions SHALL NOT need one.

#### Scenario: No session
- **WHEN** no token is available
- **THEN** the command fails before downloading, naming `gh auth login` and `GH_TOKEN`

#### Scenario: Download redirect
- **WHEN** GitHub redirects the download to its storage
- **THEN** the request to the storage does not carry the token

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
