# Tasks

## 1. Installation and migration

- [x] 1.1 Replace `setup` with `daemon install` in the manual parser and dispatch, default to system and retain `--user` and user-only `--linger`; test explicit scope, invalid flags, old-command rejection, automatic system elevation, unchanged `--host` handling and guest argv boundaries.
- [x] 1.2 Preserve version-pinned asset integrity, cleanup, prerequisite reporting, idempotency, system/user boundaries and service shutdown settings; cover checksum mismatch, rerun, missing dependencies and noninteractive permission failure in installation tests.
- [x] 1.3 Update the unprivileged release installer, README, installation docs and diagnostics to the new command and breaking migration; verify installer remains unprivileged, checksum failures leave the destination untouched, and messages no longer prescribe `sudo nestlet` or a user-writable root executable.
- [x] 1.4 Reject unsafe system-install executable sources before persistent changes, checking resolved paths and parent directories; test a CLI already invoked with sudo from a user-writable path and an unsafe host binary source, without claiming to prevent prior execution.
- [x] 1.5 Document and verify against actual release artifact naming, checksum format and attestation tooling the design's administrator-trusted, protected-path provisioning recipe and absolute-path invocation; cover sudo restricted PATH, unavailable verification and user-only alternative without changes to sudo configuration.
- [x] 1.6 Update host, CLI and SDK errors, SDK docs and existing assertions naming the removed command, preserving typed errors and foreground-host guidance; verify affected SDK and CLI diagnostics identify the new command and applicable scope.

- [x] 1.7 Rename the host executable and both systemd units to `nestletd`, migrate release archives, installer, engine and SDK discovery without aliases, and retain socket paths. Before persistent changes refuse active or enabled legacy units and unknown manager state without stopping machines; cover both scopes, inactive disabled units and `--no-units`.

- [x] 1.8 Integrate established Sigstore provenance verification for the exact official release, workflow, tag and issuer without requiring `gh`; verify missing, wrong-signer and tampered artifacts fail closed and bind verified bytes to the privileged extraction.
- [x] 1.9 Implement automatic sudo system installation from a user CLI, preserve the unprivileged `--user` path, old-unit protections, options and noninteractive behavior; test sudo denial, restricted PATH and failure cleanup.
- [x] 1.10 Update security guidance and installation docs to explain automatic elevation, trust in the invoking CLI, release availability and manual administrator alternatives; verify SDK diagnostics and installation guidance.
 
## 2. Daemon operations

- [x] 2.1 Implement system-default and `--user` status and start using the appropriate existing systemd socket/service units; show `READY`, `RUNNING` or `STOPPED` by default, with unit details under `--verbose`; test idle, running, stopped, failed and unknown states, missing manager, denied permissions and no scope fallback.
- [x] 2.2 Implement stop and restart in socket-before-service order, warn that VMs can be interrupted or destroyed, restart via socket activation, and report partial failures; test command order, failure propagation, noninteractive execution and no automatic privilege escalation.
- [x] 2.3 Implement system/user service logs and `--follow` with correct journal scope and signal handling; on eligible terminals add timestamp and component badges styled like the approved reference without changing original journal messages or inventing metadata; test stream follow, missing metadata, inaccessible journal, absent journalctl and nonzero error propagation.
- [x] 2.4 Document system and user operations, privileges, socket activation, journal access and VM consequences; verify examples match the implemented commands and distinguish idle service from failure.

## 3. CLI help and consistent presentation

- [x] 3.1 Reorganize main help into short grouped command summaries, brief examples and nested-help hints while keeping all commands and options discoverable; test main and nested help at normal and narrow widths without truncation and in monochrome.
- [x] 3.2 Implement minimal shared stream-aware style for all Nestlet-owned CLI output including help, status, errors, lists, daemon messages and Nestlet-formatted log decorations; test green/orange/red textual severities, independent stdout/stderr TTY detection and `NO_COLOR`.
- [x] 3.3 Preserve piped/structured stdout, raw journal payloads, guest PTY and non-PTY bytes, stream routing and exit codes while applying styling; test redirected and mixed streams, guest byte sequences and guest exit status.
- [x] 3.4 Update CLI help and user documentation for intentional help and inventory formatting and compatibility changes; verify examples remain readable without color and no full-screen UI is introduced.
- [x] 3.5 Show machine inventory as `NAME`, `STATUS`, `IMAGE`, `UPTIME`, `RESOURCES` with colored running/stopped states on eligible terminals, ID fallback for unnamed machines and `—` for unavailable fields; test column order, redirected output, stopped machines and names.
- [x] 3.6 Expose authorized, bounded guest CPU and memory measurements through the machines API; compute aggregate CPU percentage from two `/proc/stat` samples and memory use from `MemTotal - MemAvailable`. Test valid samples, invalid or unavailable values, older hosts or agents, nonresponsive guests and machine access controls.
- [x] 3.7 Track monotonic uptime from each successful start or restore, clear it when stopped or unknown, and expose it to inventory; test restart, snapshot restore, stop and host restart without substituting creation time or guest kernel uptime.

## 4. Completion

- [x] 4.1 Generate Bash, Zsh and Fish completion from CLI command and option definitions including nested daemon commands; test against the manual parser to detect drift, supported and unsupported shells, script-only stdout and error status.
- [x] 4.2 Ensure completion is static and never connects to a host, invokes systemd or sudo, prompts, or executes privileged calls, including incomplete and invalid words; verify using isolated command stubs without a daemon.
- [x] 4.3 Document and verify current-session and persistent activation for Bash, Zsh and Fish, prerequisites and regeneration after upgrade; any new or modified Nestlet scripts are TypeScript except the existing shell installer, retained with explicit user approval.

- [x] 4.4 Install completion automatically for available Bash, Zsh and Fish shells through the unprivileged release installer; preserve startup files, respect XDG and ZDOTDIR, regenerate on upgrades and test idempotency, generation failure and actual shell activation.
- [x] 4.5 Remove obsolete user-facing explanations of CLI changes while retaining current behavior, safety guidance and legacy-unit protection.

## 5. Cross-cutting integration

- [x] 5.1 Exercise a system installation from a separately trusted protected binary and an unprivileged user installation, plus status, start, stop, restart and logs with socket activation; verify failures, VM-impact warning and intended scope without claiming VM preservation.
- [x] 5.2 Verify migration across CLI, installer, documentation and SDKs, and run focused regression coverage for output, completion, PTY and automation contracts before archive.
