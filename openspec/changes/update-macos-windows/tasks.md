# Tasks

## 1. Verified download on all systems

- [ ] 1.1 Build `provenance.rs` on macOS and Windows: move the `sigstore` dependencies, download into a file instead of `memfd` there, name the archive of the system and list only releases that have it; unit tests of the names and of `offers` pass in the CI `native` job.

## 2. Update on macOS and Windows

- [ ] 2.1 Split what is Linux only in `update.rs` and add the macOS placement, host restart and cleanup (design 1, 4, 5); port the tests of `tests/cli_update.rs` that apply, with stand-in programs, and pass them on macOS: update, up to date, bad release, refused question, host stopped, second run, lower state database, wrong layout.
- [ ] 2.2 Add the Windows placement with the junction and the same tests; they pass on `windows-2025`.
- [ ] 2.3 Remove the refusals in `cli.rs`, refuse `--branch` by name and update `cli/help.rs`; help and refusal tests pass on the three systems.
- [ ] 2.4 Update `README.md`, `docs/runtime/README.md` and the installation page: the command, that 0.7.4 and earlier need the installer once, and that branches are Linux only; the site checks pass.

## 3. Trial with published versions

- [ ] 3.1 With permission, publish two development versions and update from the first to the second on the Windows VM, with a kept machine, host running and stopped.
- [ ] 3.2 The same on a Mac, with the permission of its owner and without restarting it.
