# Tasks

## 1. State version and development releases

- [x] 1.1 Accept and order `X.Y.Z-dev.N` in `release:prepare host`, and keep the SDK command on `X.Y.Z`; `bun test` covers the order, invalid forms and the refused SDK release.
- [x] 1.2 Create `-dev.N` releases with `--prerelease` in `guest-assets.yml`; review the generated command for a stable and a development tag, and run `bun run check`.
- [x] 1.3 Add `nestletd --state-version`; a test runs the binary without a store and checks the number and that no file appears.
- [x] 1.4 Document the development release procedure in `docs/development/README.md` and open the pull request with green CI.

## 2. Update command

- [ ] 2.1 List releases and choose by channel; unit tests cover order, both channels, drafts, unknown tags, no result and the request limit.
- [ ] 2.2 Remember the channel; tests cover a missing file, an invalid file and a refused update that keeps the previous channel.
- [ ] 2.3 Verify, extract and replace both files and the installed completion scripts; tests cover a bad signature, a directory without permission and an interruption between the two files.
- [ ] 2.4 Refuse a lower version without `--channel`, with an older state version or without `--state-version`; tests check that no file changes.
- [ ] 2.5 Ask before restarting running daemons, with `--yes`; tests cover the answer no, no terminal and no running daemon.
- [ ] 2.6 Update installed user and system daemons, restart a running user daemon and report an incomplete update; tests cover both scopes, refused sudo and the second run.
- [ ] 2.7 Add help, completion and documentation, including `install.sh` for versions up to 0.7.0, and open the pull request with green CI.

## 3. Machine names on Tab

- [ ] 3.1 Add `nestlet completion machines [running|stopped]` with its time limit and name filter; tests cover states, machines without a name, names with spaces or `$(...)`, and a host that never answers.
- [ ] 3.2 Use it in the three scripts for the six commands, passing on `--host`; run each shell for real against a fake host, including the words after the machine.
- [ ] 3.3 Document it, including that Tab may start an idle daemon, and open the pull request with green CI.

## 4. Verification with published versions

- [ ] 4.1 After the owner approves each publication, publish 0.7.1-dev.1 and 0.7.1-dev.2; check that `releases/latest` and `install.sh` still give 0.7.0.
- [ ] 4.2 Update from dev.1 to dev.2 on a user host and on a system host in the VM, with kept machines and the question answered both ways; record the results.
- [ ] 4.3 After the owner approves publishing 0.7.1, update from `dev` to it, and return from `dev` to `stable` with the same database. Check the refusal of a newer database with a local build, because no published pair differs.
- [ ] 4.4 Run the repository checks and `openspec validate --all --strict` on the final commit.
