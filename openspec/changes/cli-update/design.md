# Design

## Context

Observed in the current code:

- `cli/provenance.rs` downloads a release archive into sealed memory and checks its Sigstore signature against the release workflow and tag. Its version check already accepts `0.7.1-dev.2`.
- `nestlet daemon install` refreshes the system daemon, asks for sudo and runs `systemctl try-restart`. With `--user` it does not restart a running daemon, which keeps the old version.
- `nestletd` refuses a state database newer than it knows. Going from 0.7.0 back to 0.6.4 was tested: the daemon does not start, and the data is intact.
- The system state directory can only be read by root, so the CLI cannot look at that database.
- GitHub's `releases/latest`, which `install.sh` uses, skips prereleases.
- Completion scripts are static, and the installer writes them. Both daemons are started by their socket on the first connection.

## Goals / Non-Goals

**Goals:** one command to update everything installed locally; a development channel; no update that leaves a daemon unable to open its data; machine names on Tab.

**Non-Goals:** background checks, telemetry, exact version selection, SDK channels, and updating other machines.

## Decisions

### 1. Choosing the version

`update` lists the releases through the GitHub API and only considers tags `vX.Y.Z` and `vX.Y.Z-dev.N`. `stable` takes the highest `X.Y.Z`. `dev` takes the highest of both, so a development user also gets the final version. `X.Y.Z-dev.N` sorts before `X.Y.Z`.

The channel is one word in `$XDG_STATE_HOME/nestlet/channel`, or in `/var/lib/nestlet/channel` when root updates. Without the file it is `stable`. Deriving it from the installed version was rejected: a development user would leave the channel at each final release without asking.

Only an explicit `--channel` may install a lower version. A plain `nestlet update` never goes back.

### 2. Order of the update

1. Pick the version, and download and verify its archive.
2. Check that the CLI directory can be written and compare state versions (decision 3).
3. Show both versions and the affected daemons, and ask.
4. Replace `nestletd` and then `nestlet`, each with a rename in its directory. If it stops in between, the CLI is still the old one and a second run repeats both.
5. Rewrite the completion scripts the installer left. Shell startup files are not touched.
6. Run the new `nestlet daemon install` for each installed scope. It brings the guest files, units and system binary. Then restart the user daemon if it is running.

Reusing `daemon install` keeps one path that asks for sudo. The system archive is downloaded twice, about 10 MB, because the new CLI verifies it again.

If step 6 fails, the CLI stays updated and the command names what to run. CLI 0.7.0 with daemon 0.6.4 was tested and works, with a clear refusal for what the daemon lacks. A second `update` also repairs a system daemon left behind.

A CLI in a directory the user cannot write, such as `/usr/local/bin`, is not updated: the error says to use sudo. The current rule that refuses sudo on a CLI other users can write still applies.

### 3. Going back

`nestletd --state-version` prints the database version it writes. `update` runs it on the verified new binary and on the installed system binary, and compares with the CLI's own. A lower target is refused.

This compares programs, not the database itself, so it also refuses when the newer daemon never ran. That is safe and needs no root. There is no option to force it: the result would be a daemon that does not start. The error says to wait for a stable version that reads the data. A target without the option predates `update` and is refused too.

### 4. Development releases

`release:prepare host X.Y.Z-dev.N` follows the current path: pull request, merge, tag, workflow. The workflow creates those releases with `--prerelease`. The signature, engine and guest files are the same as in a stable release.

`release:prepare sdk` and the npm engine workflow keep accepting only `X.Y.Z`. While `main` holds a development version, an SDK release has to wait for the final host version.

Building one automatically from each merge was rejected for now: the guest file digests are pinned in the repository, so it would need a second release path.

### 5. Machine names on Tab

The scripts call `nestlet completion machines [running|stopped]`, passing on a `--host` already typed. It prints one name per line, or the short ID of a machine without a usable name. `exec` and `stop` ask for running machines, `start` for stopped ones and the rest for all.

- It waits at most one second. On any failure it prints nothing and exits 0.
- It only prints names made of letters, digits, `.`, `_` and `-` that do not start with `-`; for any other it prints the ID. The host accepts any text without control characters as a name, and Bash expands the words given to `compgen -W`, so a machine named `$(...)` could run a command.
- The first Tab may start an idle daemon through its socket, as `nestlet ps` does. It starts no machine. After `nestlet daemon stop` the socket is closed and nothing starts.

## Risks / Trade-offs

- **An update stops machines.** Kept machines stay on disk and can be started again; machines run with `--rm` are lost. On a system host this includes other users' machines, which the CLI cannot list, so the question says so.
- **GitHub limits anonymous API requests to 60 per hour and address.** The error names the limit. `install.sh` does not use the API and still works.
- **A development version may change the database before stable does.** Its user cannot return until stable catches up. The first move to `dev` says so.
- **A stopped daemon.** `daemon install` opens the socket again, so after an update the next command starts a daemon the user had stopped with `nestlet daemon stop`. It is what a reinstall does today.
- **Foreground daemons.** `update` cannot restart a `nestletd` started by hand; it says to restart it.

## Rollout

1. State version and development releases.
2. `nestlet update`.
3. Machine names on Tab.

Each is a pull request. Testing a real update needs two published versions with the command, so 0.7.1-dev.1 and 0.7.1-dev.2 come before 0.7.1. Each publication is asked for first.
