# Design

## Context

- `guest-assets.yml` builds a static archive of both programs for pull requests, in about 10 minutes together with the guest files. It builds the merge with `main`, not the branch, and does not sign it.
- Checked against the repository: anyone can list the builds of a run, and downloading one without a session answers 401.
- `nestlet daemon install` with sudo downloads and verifies the release of the CLI's own version. A branch build has no release, so today it cannot install a system daemon.
- A branch has the same version number as the last release, and guest files are pinned by digest and kept per version.

## Goals / Non-Goals

**Goals:** install a branch on any Linux x86-64 machine without publishing a version, with the same signature guarantee, and return to a published version.

**Non-Goals:** public nightly versions, forks, and replacing the `dev` channel. `dev` is for users who want to try the next version; a branch is for whoever is developing it.

## Decisions

### 1. Where the builds are

They are GitHub workflow artifacts. They need no new service and expire by themselves. The cost is a GitHub session on each machine.

Alternatives:

- **GitHub's container registry.** It needs no session, and the runtime can already read registries. It needs a public package made by hand once, a cleanup job for old builds, and a mapping from branch names to tags. It is the option to take if builds must be open to people without an account.
- **Building on the machine.** It needs Rust, Zig and protoc on each one, and takes minutes.
- **A moving prerelease.** It is a release, which this change avoids.

### 2. Which build

`branch-build.yml` runs on each push that touches the crates, the lockfile or the release scripts, and a newer push cancels the older run. It builds the branch itself. Pull requests from forks do not trigger it.

`update` asks GitHub for the newest successful run of that workflow for the branch and downloads its archive. The signature must name `branch-build.yml` at `refs/heads/<branch>` and the commit of the run. A release signature is not valid for a branch, nor the other way round.

The token is read from `GH_TOKEN`, then `GITHUB_TOKEN`, then `gh auth token`. It is sent only to `api.github.com`, never to the storage that GitHub redirects to, and never printed or saved.

### 3. Identity of a branch build

The workflow compiles in the branch and the commit. `--version` adds `+<commit>` and the rest of the program keeps `0.7.0`, so guest files, the engine check and the SDKs see no new version.

`nestlet update` compares what `--version` prints, so returning to `stable` replaces a build even when the number is the same. A branch build without a saved choice follows its own branch.

The system daemon keeps its rule: sudo only runs a verified archive. For a branch build, `daemon install` verifies the build of its own commit instead of a release.

### 4. What is refused

- **A lower state database version**, as in any update.
- **A branch that changes the guest files.** The workflow compares `guest-assets.json` with the one of the published version and, if they differ, finishes without a build and with a warning. A failed run would turn the pull request red for a change that is correct. Supporting them needs the 15 MB of guest files in each build and a directory per commit.

## Risks / Trade-offs

- **A branch may change the state database and change its mind.** Two different version 6 databases would look the same. The command warns before installing a branch whose database version is higher than the installed one, and recommends a test machine.
- **Whoever can push to the repository can sign a branch build.** It is the same trust as today for tags, and the user names the branch. System daemons still ask for sudo.
- **A deleted branch or an expired build.** `update` fails, says so, and changes nothing. A new push or a manual run makes another one.
- **More CI.** One extra job per push. The repository is public, so it costs time and not money.

## Rollout

1. Builds: workflow, signature and `--version`.
2. `nestlet update --branch`.

Both go in one pull request, because the second is the test of the first. It is tested on the VM with a real branch and publishes nothing.
