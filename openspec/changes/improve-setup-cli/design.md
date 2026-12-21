# Design

## Context

The release `install/install.sh` already installs both executables under `~/.local/bin` by default without root. The Rust CLI uses a manual parser in `cli/args.rs`; `cli/setup.rs` already has system and user installation paths, unit generation, asset checks and explicit linger handling. The system host runs separately under systemd; the CLI connects over a socket and is not a host manager. Current specs contain historical user-only assumptions that conflict with the current system-default implementation; this change updates the affected contracts without implying a new security model.

## Goals / Non-Goals

- Make system versus user installation and operations explicit, safely address sudo PATH, and make systemd socket activation visible.
- Improve all Nestlet-owned CLI presentation and static shell discovery while preserving process and automation contracts.
- Do not implement remote management, new socket permissions, a full-screen interactive interface, or a guarantee that running machines survive host shutdown.

## Decisions

### Installation and privilege boundary

Keep the existing unprivileged release installer, version selection, checksum behavior and configurable install directory; change its final instructions. Replace the manual parser's `setup` entry with `daemon install`, default system, `--user` alternative, keeping applicable options including user-only `--linger`. Preserve existing argument parsing, `--host` handling and guest argument boundaries, including guest arguments after `--`. There is deliberately no compatibility alias; document migration in README, help and release-facing documentation, and update stale diagnostics, SDK guidance and tests throughout the repository.

When an unprivileged user requests the default system installation, the CLI obtains the matching official release and its signed provenance, verifies both the artifact digest and the expected repository, release workflow, tag and OIDC issuer using an established Sigstore library inside Nestlet, and only then requests sudo. Do not require the user to install GitHub CLI or accept a companion checksum as proof of authenticity. A missing release, unavailable verification material, unexpected signer, denied sudo or failed verification is an error, not a reason to fall back to unverified installation.
 
Bind the verified bytes to the archive consumed by the privileged extraction so another process cannot substitute them after verification. Extract only the expected binaries into a root-owned private directory, run the verified root-owned CLI by absolute path and preserve the existing check of its resolved path, parents and host binary. Keep legacy-unit migration checks before persistent system changes, pass requested options without shell evaluation, clean temporary files, do not modify sudo configuration, and report any failure without claiming success. `--user` remains unprivileged. Other daemon commands do not implicitly escalate. Noninteractive installation must not hang waiting for credentials.
 
The invoking user's CLI constructs the sudo commands. If that CLI is compromised it can request arbitrary privileged commands; verification by that same CLI does not protect against its compromise. Automatic elevation deliberately accepts this trust assumption, and the prompt and documentation must make it clear. An administrator can instead install a verified system package or invoke a separately trusted CLI by absolute path.

### Lifecycle and journal

Dispatch to the existing systemd manager and `nestletd.socket`/`nestletd.service` units; system is default and `--user` selects `systemctl --user`/`journalctl --user`. Start starts the socket so it can activate the host on demand. Status shows `READY` when the socket is active and the service inactive, `RUNNING` when the service is active, and `STOPPED` when both are inactive; `--verbose` also reports each unit. A failed unit, inaccessible manager or unknown state is reported as an error rather than a healthy state. Stop stops socket then service, and restart does those steps before starting the socket; report individual failures and avoid a false success, including partial state. Concurrent socket clients/systemd jobs can race; no atomicity or complete prevention of externally initiated reactivation is promised. Warn before stop/restart that the host's VMs may be interrupted or destroyed; this is an explicit command, not an interactive confirmation. Reuse existing service stop timeout and cleanup behavior, not a new VM preservation guarantee. Logs reads the service journal; `--follow` streams with normal signal handling and an error status for actual failures. Terminal decorations use journal metadata when available and never invent a component; retain original message payloads and keep redirected journal output uncolored. Neither system status/logs nor lifecycle commands automatically use sudo, change scope on error, or require privileged calls for completion.

### Daemon naming and migration

Rename the executable from `nestlet-host` to `nestletd`, including release archives, the unprivileged installer, engine lookup, SDK discovery, generated guidance and tests. Rename both systemd units to `nestletd.socket` and `nestletd.service`; keep the existing system and user socket paths so existing clients can still connect.

Before changing systemd units, detect the old `nestlet.socket` and `nestlet.service` in the selected scope. If either is active or enabled, refuse installation without stopping it or touching persistent installation state; explain that migrating requires the operator to stop and disable the old units explicitly and may interrupt or destroy machines. Report an inaccessible or unknown manager rather than assuming it is safe. Once the old units are inactive and disabled, install the new units normally. `--no-units` does not manage systemd. Document this breaking executable and unit migration; no compatibility alias or duplicate daemon is installed.

### Help, styling and process boundaries

Use the existing manual parser and concise grouped help for a compact top-level title, one-sentence purpose, grouped one-line command summaries, brief examples and pointers to nested `--help`; detailed nested help retains every supported name, option and operation. Wrap at terminal width with sensible fallback when width is unavailable; never truncate content, even on narrow terminals. Text labels and layout convey severity and hierarchy without color. Document the intentional help-text change; do not promise byte-identical help.

Use a small shared Rust formatting facility, reusing an existing dependency if suitable, otherwise minimal standard-library ANSI sequences rather than a new dependency. Ratatui is a full-screen TUI and is inappropriate for ordinary streaming command output. Apply a coherent green success / orange warning / red error / subdued-detail vocabulary to all Nestlet-owned surfaces: help, diagnostics, lists, daemon status and Nestlet-added log decorations, not just installation. Choose styling independently for stdout and stderr using each stream's TTY status and `NO_COLOR` presence. Never style pipe-consumed output or alter raw journal entries. Preserve stdout/stderr routing and exit codes, and pass guest stdout/stderr and PTY streams untouched byte-for-byte, including existing signals and terminal behavior. Do not wrap guest bytes in formatted labels.

### Machine inventory and guest measurements

Show inventory columns in the order `NAME`, `STATUS`, `IMAGE`, `UPTIME`, `RESOURCES`; use the ID where a machine has no name. Color running and stopped statuses on an eligible terminal, while retaining readable uncolored redirected output. This intentionally changes inventory columns and exact text.

Report CPU and memory consumption measured inside the Linux guest, not assigned capacity or the host hypervisor process. Calculate aggregate CPU percentage of total vCPU capacity from two `/proc/stat` samples; report guest memory in use as `MemTotal - MemAvailable` from `/proc/meminfo`. Expose the measurements through the machines API with the existing machine authorization boundary. Query only running guests and bound measurement latency so an unresponsive guest does not prevent listing other machines; preserve individual unavailable values as `—`, including with an older host or agent. Do not invent values or conflate failed measurement with an idle guest.

Track uptime with a monotonic clock from the last successful machine start or restore observed by the host; clear it when the machine stops or its state becomes unavailable. A stopped machine or a host that cannot provide uptime shows `—`. Snapshot restore starts a new host-observed uptime, rather than treating the restored guest kernel's `/proc/uptime` as the new start time. Update API compatibility, consumers and tests for the additive metrics contract; do not make privileged calls or expose another user's machines.

### Completion and shell activation

Generate static completion from the manually maintained command and option definitions, for example `nestlet completion bash|zsh|fish`, without probing systemd, daemon state, invoking sudo or evaluating user input as code. Share definitions with help where practical and test completion against supported parser commands and options to prevent drift. Preserve shell quoting. Retaining the parser avoids introducing clap and changing guest argv or `--host` behavior; migrating to clap is an alternative but is not part of this change. Document directly runnable activation (using an installed CLI accessible on PATH):

```sh
# Bash, current shell; bash-completion may be needed on the platform
source <(nestlet completion bash)
# Zsh, current shell, after compinit
autoload -Uz compinit && compinit
source <(nestlet completion zsh)
# Fish, current shell
nestlet completion fish | source
```

Add corresponding persistent shell-config instructions and explain completion must be regenerated after upgrades. Completion emits only script text to stdout; unsupported shells fail nonzero on stderr. These examples execute the user's installed unprivileged CLI only; they are not root provisioning instructions. Any Nestlet scripts added or modified for generation, packaging or tests are TypeScript, except the existing `install/install.sh`: the user explicitly approved retaining this shell entry point so installation continues to work without Node or Bun. Shell commands in user documentation are not repository scripts.

## Risks / Trade-offs

- A root-owned location alone does not authenticate contents. Verify the official release's signed provenance before elevation, bind verification to the bytes consumed by root, and never execute a user-writable binary as root. A compromised invoking CLI can nevertheless alter its sudo requests.
- Service operations depend on local systemd and journal access. Permission failures and partial operations are surfaced, not silently retried under another identity. Stop and restart can destroy machines.
- Help, inventory columns and the removed command intentionally break consumers of exact text or old invocation; other output, process status and guest streams keep their contracts. Guest metrics add bounded latency and may be unavailable, including for older hosts or agents. Shell integrations must refresh generated definitions after upgrades.
- Historical specs mention user-only socket defaults while current code supports system sockets; do not accidentally weaken socket ownership checks or broaden this change into discovery redesign.
