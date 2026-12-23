# cli-update

## ADDED Requirements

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
