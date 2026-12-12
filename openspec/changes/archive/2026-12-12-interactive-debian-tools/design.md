## Context

The installed Debian profile configures `/bin/sh`. The CLI allocates a host PTY for interactive runs but sends an empty environment in `AttachStart`. The agent mounts procfs with `hidepid=2,subset=pid`; package installation can succeed even though monitoring binaries cannot open `/proc/stat`.

## Decisions

- Keep `default_shell` as the owner of the default executable; set it to `[/bin/bash, -i]` in the installed Debian profile. Do not select Bash for Alpine, replace an explicit shell, or copy the host environment. Add only a bounded, valid `TERM` to PTY attachments; use `xterm` when needed. Use existing Attach environment handling rather than a new wire field for `TERM`.
- Introduce one default-off, foreground-only host setting for system statistics. Negotiate support before running a guest command, using an additive guest capability and selected mode. Do not infer this setting from networking, terminal dimensions or process privileges.
- Keep PID namespace and proc mount ownership together. Mount procfs from inside the new PID namespace before executing the workload, with a scoped namespace init that reaps descendants and preserves PTY signals and exit status. Do not simply drop `subset=pid` in the boot guest PID namespace: that would expose the guest agent's process and descriptors.
- Keep the mount read-only, nodev, nosuid and noexec. Establish the capabilities required for `apt` and monitoring while preventing mount or remount, access through ancestor process roots or retained descriptors, and writes to guest kernel controls. Check the exposure of other guest-global proc entries before approval; deny privileged kernel interfaces. If the required scope cannot be isolated, stop rather than broadening the existing default. These are guest metrics, not host metrics.
- Keep the networking behavior and 512 MiB disk unchanged. An individual VM's APT indexes and installed packages remain ephemeral. Do not preinstall packages implicitly.

## Verification

Use a real terminal and KVM with the Debian image: type a command, send the Up key sequence, press Enter, and assert the command runs again. Verify TERM with explicit TTY argv, piped no-TTY behavior, resize and Ctrl-C. In a separate disposable run, update APT indexes, install `htop` and `procps`, exercise `htop` in a PTY and run `top -b -n1`. Assert `/proc/stat` and `/proc/meminfo` are readable in the opted-in session and `/proc/stat` is absent under the default policy. Verify PID isolation, denied remount and guest kernel writes, cleanup on disconnect and failure against an incompatible agent. Activate matching binaries and guest assets only with separate installation authorization and no active VM.
