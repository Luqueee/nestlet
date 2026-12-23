# cli-update

## ADDED Requirements

### Requirement: Update from a branch
`nestlet update --branch NAME` SHALL install the newest successful build of that branch of the Nestlet repository for the CLI and the installed daemons, and remember it for later updates. It SHALL apply the same confirmation and state database rules as any update, and SHALL replace nothing unless the build is signed for that branch and commit. `--branch` and `--channel` SHALL be mutually exclusive.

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

### Requirement: GitHub session for branch builds
Branch builds SHALL be downloaded with the token of `GH_TOKEN`, `GITHUB_TOKEN` or the `gh` program, in that order. The token SHALL only be sent to `api.github.com` and SHALL NOT be printed or stored. Published versions SHALL NOT need one.

#### Scenario: No session
- **WHEN** no token is available
- **THEN** the command fails before downloading, naming `gh auth login` and `GH_TOKEN`

#### Scenario: Download redirect
- **WHEN** GitHub redirects the download to its storage
- **THEN** the request to the storage does not carry the token
