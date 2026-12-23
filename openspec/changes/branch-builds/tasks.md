# Tasks

## 1. Signed builds

- [x] 1.1 Add `branch-build.yml`: build, guest file comparison, attestation and a single archive kept 30 days; push a test branch and check the build, the signature with `gh attestation verify` and that no tag or release appears.
- [x] 1.2 Compile in the branch and commit and print them in `--version`; tests cover a branch build and a published one, and `release:binaries` still gives identical bytes twice.
- [x] 1.3 Document it in `docs/development/README.md`.

## 2. Update from a branch

- [x] 2.1 Find and download the newest build with a token; tests cover the token order, no token, no build, an expired one and a redirect without the token.
- [x] 2.2 Verify the signature for branch and commit; tests cover another branch, another commit and a release signature.
- [x] 2.3 Add `--branch`, remember it, follow it and return with `--channel`; tests cover each scenario of `cli-update`, including the same version number and the warning for a higher database.
- [x] 2.4 Install the system daemon from the build of the CLI's own commit; tests cover the verified archive and an expired build.
- [x] 2.5 Add help, completion and documentation, and open the pull request with green CI.
- [x] 2.6 On the VM, install a branch on a user host and a system host, follow it to a second build and return to `stable`; record the results.
  - From 0.7.0 to `0.7.0+8d47b64a` and then `0.7.0+baadc47f`: both daemons ran the new build, and a kept machine on each started again with its file.
  - Returning to the published 0.7.0 is refused, because it has no `--state-version`; `install.sh` and `nestlet daemon install` returned to it with the machines intact. 0.7.1 is the first version that `--channel stable` can return to.
