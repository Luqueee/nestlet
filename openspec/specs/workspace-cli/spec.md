# workspace-cli Specification

## Purpose

Let a local user enter a fresh Nestlet microVM and inspect active microVMs from another terminal with familiar commands.

## Requirements

### Requirement: Docker-style foreground run

The CLI SHALL accept `nestlet run [OPTIONS] IMAGE [COMMAND] [ARG...]`, with `-i`, `-t` and combined `-it`. Bare `nestlet run` SHALL open `/bin/sh` on the `alpine` image with input and a TTY. A missing image SHALL be pulled by the host under its registry policy when the machine starts; the CLI SHALL NOT substitute another image or shell.

#### Scenario: Enter the default image
- **WHEN** a user runs `nestlet run` on a terminal
- **THEN** a new microVM opens an interactive guest shell on `alpine`, pulling it first if the catalog lacks it, and keeps running after the shell exits

#### Scenario: Use an explicit image and command
- **WHEN** a user runs `nestlet run -it alpine /bin/sh`
- **THEN** the CLI attaches the terminal to the explicit argv without requiring a separator

#### Scenario: Use image command defaults
- **WHEN** a user specifies an image but omits the command
- **THEN** the CLI uses the image's OCI defaults and reports an error if there is no executable

### Requirement: Active VM inventory

`nestlet ps` and `nestlet list` SHALL list the current user's active microVMs on their shared local CLI host, with machine ID, name, image and state, as tab-separated columns. Inventory SHALL NOT spawn a host process itself (a host held by systemd socket activation MAY start when the CLI connects), reveal arguments or environment, or include separate private hosts.

#### Scenario: Inspect from a second terminal
- **WHEN** a machine started by `nestlet run` is alive and the owner lists machines from another terminal
- **THEN** the listing contains that machine, with the image it was started from, while it is alive and omits it after it is deleted

#### Scenario: Image shown by name
- **WHEN** a machine was started from `alpine:3.20`
- **THEN** its IMAGE column shows `alpine:3.20`, or the short digest (`sha256:` and 12 hex digits) when the host recorded no reference

#### Scenario: Host unavailable
- **WHEN** a configured host cannot be contacted or the inventory call fails
- **THEN** the CLI reports the failure and exits nonzero rather than displaying a successful empty inventory

### Requirement: Opt in to networking for one foreground run

The CLI SHALL accept `--network` before the image for `nestlet run`. With no image or command, `nestlet run --network` SHALL open the default shell on the default image. The option SHALL NOT enable networking for later runs, private SDK hosts, or other machines. The CLI SHALL fail explicitly if the host refuses NAT networking (`"nat": false`, or no passt; NAT is allowed by default) and SHALL report the host's reason.

#### Scenario: Enable network on the default shell
- **WHEN** a caller uses `nestlet run --network` with a compatible host and guest
- **THEN** the default interactive shell opens in a machine with outbound networking and DNS

#### Scenario: Use network with explicit arguments
- **WHEN** a caller uses `nestlet run -it --network debian /bin/sh`
- **THEN** the CLI uses the chosen image and explicit guest argv with a terminal and the network opt-in

#### Scenario: Preserve the disconnected default
- **WHEN** a caller next runs `nestlet run` without `--network`
- **THEN** the new machine is disconnected regardless of previous runs

#### Scenario: An older host does not acknowledge networking
- **WHEN** the caller requests networking and the host does not offer NAT networking
- **THEN** the CLI reports the refusal and starts no machine instead of presenting it as network-enabled

#### Scenario: The host says why it refuses networking
- **WHEN** the caller requests networking on a host without passt, or with `"nat": false`
- **THEN** the CLI prints the host's reason (`install the passt package`, or `remove "nat": false from host.json`), exits nonzero and starts no machine

### Requirement: Terminal type for guest PTY sessions

The CLI SHALL propagate a usable terminal type when allocating a guest PTY. It SHALL preserve a valid non-empty local `TERM` and use `xterm` when it is absent or invalid. It SHALL NOT forward the rest of the caller environment or change configured or explicit command selection. Non-PTY runs SHALL NOT acquire a CLI-provided terminal type.

#### Scenario: History with the configured Debian shell
- **WHEN** a terminal user enters a Debian profile configured to use Bash interactively, types a command and presses Up at the next prompt
- **THEN** Bash recalls the command without printing a literal escape sequence

#### Scenario: An explicit command uses a TTY
- **WHEN** the user runs an explicit command requesting a PTY
- **THEN** the CLI preserves argv and the program receives the usable terminal type

#### Scenario: Piped command
- **WHEN** a command runs without a PTY
- **THEN** the CLI does not add or override `TERM`

### Requirement: Host discovery without configuration
The CLI SHALL connect to `--host` or `NESTLET_HOST` when given and otherwise to the standard socket (see `system-host`). It SHALL NOT read `host.json` or `NESTLET_CONFIG`, SHALL NOT spawn a host, and SHALL keep checking who owns the socket and its directory. When nothing answers, it SHALL fail naming `nestlet daemon install` and starting `nestletd` in the foreground.

#### Scenario: Standard socket
- **WHEN** a user runs any command with no flags, environment or files
- **THEN** it connects to the standard socket

#### Scenario: System and user host both present
- **WHEN** a system host and a user host of the same user both answer
- **THEN** the command uses the system host

#### Scenario: Nothing answers
- **WHEN** the socket does not exist or no systemd unit answers it
- **THEN** the CLI exits nonzero with a message naming `nestlet daemon install` and the foreground host command

#### Scenario: Insecure socket
- **WHEN** the socket or its directory can be changed by someone other than its owner, or the owner is not root (system socket) or the user (user socket)
- **THEN** the CLI refuses to connect and says why

### Requirement: Run keeps the machine
The machine of a `nestlet run` SHALL keep running after its command ends, unless `--rm` was given, and the CLI SHALL say how to enter and remove it. `--name NAME` SHALL name the machine.

#### Scenario: Remove on exit
- **WHEN** a user runs `nestlet run --rm -it alpine /bin/sh` and leaves the shell, presses Ctrl-C on the CLI or the CLI receives SIGTERM or SIGHUP
- **THEN** the machine is deleted, as before this change

#### Scenario: Leave a kept machine
- **WHEN** the command of a `nestlet run` without `--rm` ends
- **THEN** the CLI exits with the process's status and prints on stderr the machine ID with the commands to enter it and to remove it

### Requirement: Manage kept machines
The CLI SHALL provide `nestlet exec [-i|-t|-it] MACHINE COMMAND [ARG...]`, `nestlet stop MACHINE`, `nestlet start MACHINE` and `nestlet rm [-f] MACHINE`, through `RunMachineProcess`, `StopMachine`, `RestartMachine` and `DeleteMachine`. `MACHINE` SHALL be a machine ID or the exact name of a live machine, resolved with `ListMachines`. `rm` without `-f` SHALL refuse a running machine.

#### Scenario: Enter a kept machine
- **WHEN** a user runs `nestlet exec -it ID /bin/sh` for a machine that `nestlet run` left running
- **THEN** a shell opens in that machine, with the files the earlier run left, and leaving it does not stop or delete the machine

#### Scenario: Stop and start
- **WHEN** a user stops a kept machine and starts it again
- **THEN** the machine is stopped while listed as `stopped` and then boots again from the disk it kept, with its ID and name unchanged

#### Scenario: Remove
- **WHEN** a user runs `nestlet rm` on a running machine, then `nestlet rm -f`
- **THEN** the first refuses and names `stop` and `-f`, and the second deletes the machine and its disk

#### Scenario: Unknown or ambiguous machine
- **WHEN** `MACHINE` matches no machine ID and no live machine name
- **THEN** the CLI exits nonzero and names the reference, without touching any machine

### Requirement: Kept machines across a host restart
After a host stop and start, `nestlet ps` SHALL list a kept machine as `stopped`, `nestlet start` SHALL boot it again and `nestlet exec` SHALL enter it once it runs.

#### Scenario: Come back after a restart
- **WHEN** a user restarts the host service and then runs `nestlet ps`, `nestlet start box` and `nestlet exec box cat /marker`
- **THEN** the machine is listed as stopped, starts, and shows the file the earlier run wrote

### Requirement: CLI version and current error guidance
The CLI SHALL report its own package version without contacting a host when invoked with `--version`. Main help and shell completion SHALL expose the option. Invalid arguments SHALL fail on stderr and direct the user to current help rather than presenting an outdated command list.

#### Scenario: Version without a host
- **WHEN** a user runs `nestlet --version` without a reachable host
- **THEN** the CLI prints `nestlet` and its package version to stdout and exits successfully

#### Scenario: Discover version
- **WHEN** a user requests main help or root command completion
- **THEN** `--version` is included

#### Scenario: Invalid arguments
- **WHEN** a user supplies an unknown command or adds arguments to `--version`
- **THEN** the CLI exits nonzero and directs the user to `nestlet --help` without advertising obsolete commands

### Requirement: Snapshot commands
The CLI SHALL provide `nestlet snapshot MACHINE NAME [--memory]`, which saves the disk unless `--memory` is given, `nestlet run --snapshot NAME [COMMAND [ARG...]]`, `nestlet snapshots` and `nestlet snapshots rm NAME`. They SHALL use the machines API. The listing SHALL show name, kind, image, creation time and size, aligned on a terminal and tab-separated otherwise.

#### Scenario: Save and start again
- **WHEN** a user saves a machine with `nestlet snapshot web ready`, removes it and runs `nestlet run -it --snapshot ready /bin/sh`
- **THEN** the shell runs in a new machine with the saved files

#### Scenario: Command after a snapshot
- **WHEN** a user runs `nestlet run --snapshot ready alpine`
- **THEN** `alpine` is the command to run in the new machine, not an image

#### Scenario: Remove a snapshot
- **WHEN** a user runs `nestlet snapshots rm ready`
- **THEN** it disappears from `nestlet snapshots` and machines started from it keep running

### Requirement: Copy files with a machine
The CLI SHALL provide `nestlet cp [--exclude NAME]... SOURCE DEST`. Exactly one of SOURCE and DEST SHALL be `MACHINE:PATH`, where MACHINE is an ID or a live name and PATH is absolute. A Windows drive letter SHALL be read as a local path. The other side is a local path.

#### Scenario: Two local or two machine paths
- **WHEN** neither side, or both sides, are `MACHINE:PATH`
- **THEN** the CLI exits nonzero without connecting

### Requirement: What a copy writes
`nestlet cp` SHALL copy a regular file or a directory with its contents, keeping file modes where the receiving system has them, copying symbolic links without following them, overwriting existing files and leaving other files. A failed copy SHALL exit nonzero and MAY leave part of the files.

#### Scenario: Destination is a directory or a new name
- **WHEN** DEST is an existing directory
- **THEN** the copy goes inside it under the source name; otherwise the copy takes the DEST name and missing parents are created

#### Scenario: Contents of a directory
- **WHEN** SOURCE is `.` or ends in `/.`
- **THEN** the contents of that directory are copied into DEST

#### Scenario: Exclude
- **WHEN** `--exclude NAME` is given
- **THEN** every file or directory with that exact name is skipped at any depth

#### Scenario: Copy a project in
- **WHEN** a user runs `nestlet cp --exclude node_modules . t:/app` and `/app` does not exist
- **THEN** `/app` holds the contents of the current directory without any `node_modules`

#### Scenario: Copy results out
- **WHEN** a user runs `nestlet cp t:/app/coverage .`
- **THEN** `./coverage` holds the files of `/app/coverage` from the machine

#### Scenario: Large file
- **WHEN** a user copies a file of 200 MiB in and out again
- **THEN** both copies complete and the bytes are the same

#### Scenario: Entry that leaves the destination
- **WHEN** a machine sends an entry that would be written outside the local DEST, by its name or through a symbolic link
- **THEN** the CLI writes nothing outside DEST and exits nonzero

#### Scenario: Missing source
- **WHEN** SOURCE does not exist on either side
- **THEN** the CLI exits nonzero, names the path and creates nothing

#### Scenario: Stopped machine or no tar
- **WHEN** the machine is not running, or its image has no `sh` or `tar`
- **THEN** the CLI exits nonzero with a message that says which
