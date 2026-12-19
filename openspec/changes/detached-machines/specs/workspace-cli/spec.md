## MODIFIED Requirements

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

## ADDED Requirements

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
