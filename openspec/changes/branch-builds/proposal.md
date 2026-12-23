# Proposal

## Why

Trying a change on another machine needs a published version today, even a development one: pull request, tag and release. The workflow already builds the programs of most pull requests, but nothing can install them.

## What Changes

- **`nestlet update --branch NAME`** installs the newest build of a branch of the Nestlet repository, for `nestlet`, `nestletd` and the installed daemons. `main` works like any other branch.
- **The branch is remembered.** A later `nestlet update` takes the next build of that branch. `nestlet update --channel stable` returns to published versions.
- **A build for every push** that changes the programs, signed by GitHub like a release. It creates no tag and no release, and GitHub deletes it after 30 days.
- **Branch builds identify themselves.** `nestlet --version` prints `0.7.0+1a2b3c4d`, with the commit.

GitHub only lets signed-in users download builds. The command uses `GH_TOKEN` or the session of the `gh` program.

A machine without Nestlet installs it with `install.sh` first and then runs `nestlet update --branch NAME`.

Not included: branches of forks, branches that change the guest files, building on the user's machine, and branch builds of the SDKs.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `cli-update`: updating from a branch.
- `host-installation`: signed builds of each branch and the version they print.

## Impact

- `crates/nestlet-runtime`: `cli/update.rs`, `cli/provenance.rs`, `cli/bootstrap.rs`, `cli/args.rs`, `cli/help.rs` and the `--version` of both programs.
- A new workflow, `.github/workflows/branch-build.yml`, that reuses `release:binaries`.
- `README.md`, `docs/runtime/README.md` and `docs/development/README.md`.
- Depends on `cli-update`. No change to the gRPC API, the SDKs or the release procedure.
