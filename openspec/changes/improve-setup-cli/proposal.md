# Proposal

## Why

Installing the CLI and operating its host should be understandable without making the CLI itself require root. Today `nestlet setup` obscures the system versus user choice, `sudo nestlet` can fail when the executable lives in `~/.local/bin`, and host controls, completion and output lack a coherent command-line experience.

## What Changes

- Keep release CLI installation unprivileged by default. Replace `nestlet setup` with `nestlet daemon install`, defaulting to system and accepting `--user`; there is no alias. This is a breaking CLI and guidance change.
- Make system installation work directly from a user-installed CLI: verify the official release's signed provenance within Nestlet, request sudo when needed, and install only the verified release. Do not require GitHub CLI, execute a user-writable binary as root, or change sudo configuration.
- Rename the host executable to `nestletd` and its systemd units to `nestletd.service` and `nestletd.socket`, preserving the existing socket path. Migrate release packaging and SDK discovery; refuse automatic installation over active or enabled old units rather than stopping existing machines.
- Add `nestlet daemon status`, `start`, `stop`, `restart` and `logs` with follow mode for system and user systemd hosts, accounting for socket activation and the impact on running VMs.
- Add Bash, Zsh and Fish command and option completion, installed and activated automatically by the user-local release installer for available shells, with no privileged operations during completion.
- Unify readable grouped help and lightweight green/orange/red status styling across all Nestlet-owned CLI output. Show concise daemon status by default, with systemd details on request, and decorate terminal logs with component badges. Color only a TTY stream without `NO_COLOR`; preserve pipe-friendly output, exit codes, PTY semantics, raw journal messages and guest process bytes. No full-screen TUI.
- Change the machine inventory to show name, status, image, uptime and actual guest CPU and memory consumption. Extend the host API to obtain real guest measurements rather than presenting assigned resources or fabricated data; show unavailable measurements explicitly.
- Update affected help, diagnostics, documentation, tests, and current OpenSpec contracts, including SDK guidance that names the old command. New or modified Nestlet scripts are TypeScript, except the existing shell installer, whose shell entry point is retained by explicit user approval.

## Capabilities

### New Capabilities
- `daemon-cli`: System and user host lifecycle, socket-aware operations and logs.
- `cli-presentation-completion`: Consistent CLI presentation and safe shell completion.

### Modified Capabilities
- `host-installation`: Replace setup and installer guidance while preserving asset verification and service shutdown guarantees.
- `workspace-cli`: Replace obsolete discovery guidance and preserve CLI behavior.
- `architecture-governance`: Update the host-installation exemption's command name.
- `machine-workloads`: Update unavailable-runtime guidance.
- `sdk-bundled-engine`: Update missing-engine guidance.
- `typescript-workspace-client`: Update installation error guidance.

## Impact

Affected areas include the Rust CLI, host and guest metrics, machines API, systemd integration, release installation guidance, README and user-facing docs, SDK diagnostics and their tests, shell integration, and the above specifications. The inventory columns and exact output intentionally change. The established installer remains usable without root. A user-installed CLI can request sudo to install a verified system release; a compromised user CLI can alter the privileged commands it requests, so this is not a boundary against a compromised invoking user. Running stop or restart can destroy or interrupt active VMs. The change does not add a remote host manager. 
