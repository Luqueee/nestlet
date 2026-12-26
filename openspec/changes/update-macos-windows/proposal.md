# Proposal

## Why

`nestlet update` only works on Linux. On macOS and Windows it is refused and the user has to run the installer again and then `nestlet daemon install`. Releases already publish signed archives for both systems, so the command can do it.

## What Changes

- `nestlet update` and `--channel stable|dev` work on macOS (Apple Silicon) and Windows (x86-64), for the installation made by `install.sh` or `install.ps1`.
- It installs only a release archive whose signature it verified, keeps the previous version on disk and points the host at the new one.
- It asks before stopping machines, and a host that was stopped stays stopped.
- `--branch` stays Linux only and is refused by name elsewhere: branch builds have no macOS or Windows programs.
- Versions up to 0.7.4 do not have the command on these systems: the installer is needed once more.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `cli-update`: update on macOS and Windows; branch builds only on Linux.
- `macos-host`: `nestlet update` is no longer an unavailable feature.
- `windows-host`: `nestlet update` is no longer an unavailable feature.

## Impact

- `crates/nestlet-runtime`: `cli.rs`, `cli/update.rs`, `cli/provenance.rs`, `cli/launchd.rs`, `cli/signin.rs`, `cli/help.rs`, `tests/cli_update.rs`.
- The `sigstore-*` crates become dependencies of the macOS and Windows programs, about 90 more crates in their tree and a larger download.
- README, runtime guide and installation page. Installers and release workflow do not change.
