# Proposal

## Why

Updating Nestlet takes two steps today: run `install.sh` again, then `nestlet daemon install`. Nothing says a new version exists, and there is no way to try a version before it is released to everyone. Commands that take a machine also need its name typed in full.

## What Changes

- **`nestlet update`** installs the newest version of `nestlet`, `nestletd` and the installed daemons. It uses the signature check that `nestlet daemon install` already has.
- **Two channels.** `stable` is the default. `nestlet update --channel dev` moves to development versions such as `0.7.1-dev.2`, and `--channel stable` moves back. The choice is remembered.
- **Warning before machines stop.** Updating a running daemon restarts it and stops its machines, so the command asks first. Scripts pass `--yes`.
- **Safe way back.** An older version that cannot read the current state database is refused before anything changes.
- **Development releases.** The owner publishes them with the current release procedure and a `X.Y.Z-dev.N` version. GitHub marks them as prereleases, so `install.sh` and the SDKs never pick one.
- **Tab completes machine names** in `exec`, `start`, `stop`, `rm`, `snapshot` and `fork`, for Bash, Zsh and Fish.

Not included: automatic updates or notices, choosing an exact version, development versions of the SDKs, completing snapshot, volume or image names, and removing the guest files of old versions.

## Capabilities

### New Capabilities

- `cli-update`: updating the CLI and its daemons, channels, and moving between them.

### Modified Capabilities

- `cli-presentation-completion`: completion may ask the host for machine names.
- `host-installation`: development versions in the release command and the release workflow.

## Impact

- `crates/nestlet-runtime`: a new `cli/update.rs`; `cli/provenance.rs`, `cli/completion.rs`, `cli/args.rs`, `cli/help.rs` and `bin/nestletd.rs`.
- `scripts/release/version.ts`, `scripts/release/prepare.ts` and `.github/workflows/guest-assets.yml`.
- `docs/runtime/README.md`, `docs/development/README.md` and `README.md`.
- No change to the gRPC API or the SDKs. Like `nestlet daemon install`, updating manages the local installation and is not a host operation.
- Versions up to 0.7.0 have no `update` command: they need `install.sh` once more.
