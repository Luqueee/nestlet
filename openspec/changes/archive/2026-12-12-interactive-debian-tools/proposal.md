## Why

The installed Debian default shell has no line editing, the CLI drops `TERM`, and the intentionally restricted guest `/proc` makes installed `htop` and `top` fail. Network and APT work independently of these issues.

## What Changes

- Use Debian's interactive Bash in the local installation profile and pass the terminal type on TTY attachments. Preserve explicit commands, configured shells and non-TTY execution.
- Offer an explicit host configuration opt-in for read-only guest system statistics on foreground attachments, with an isolated process view. Keep the existing restricted procfs for all other workspaces. Enable the opt-in in the local trusted Debian profile only when updating that installation.
- Keep fresh, disposable guest disks, existing disk size, and per-run networking. Do not preinstall packages or change the image to work around missing kernel interfaces.

## Capabilities

### Modified Capabilities

- `workspace-cli`: usable guest terminal type and a documented Debian interactive profile.
- `host-workspace-api`: host-owned opt-in for the foreground guest system view.
- `oci-workspaces`: an isolated guest procfs mode usable by Linux monitoring tools.

## Impact

CLI environment, host configuration, guest protocol and process lifecycle, documentation and real KVM tests. Guest-global Linux statistics become visible only in the opted-in mode. This does not grant access to host OS resources. Requires explicit approval of the modified guest procfs policy before applying.
