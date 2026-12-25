# macos-host Specification

## Purpose

Let one user of an Apple Silicon Mac run Nestlet machines on the system's own hypervisor, without a Linux VM of their own, and say exactly what such a host does not offer.

## Requirements

### Requirement: Supported Macs
A macOS host SHALL run on Apple Silicon as the current user, without root, through the VZ backend. On an Intel Mac the installer and `nestletd` SHALL refuse, naming the architecture. Documentation SHALL list the macOS versions and Macs on which real guests were run and SHALL call any other untested.

#### Scenario: Intel Mac
- **WHEN** a user runs the installer on an Intel Mac
- **THEN** it exits nonzero before downloading anything and says that Apple Silicon is required

#### Scenario: Reading the documentation
- **WHEN** a user looks up their macOS version
- **THEN** the documentation says whether real guests were run on it, with the hardware used

### Requirement: Image machines on macOS
A macOS host SHALL pull `linux/arm64` images and run them as machines, with `run`, `exec`, terminals, `ps`, `start`, `stop`, `rm`, NAT and the loopback forward of the SDKs, with the meaning they have on Linux. An image without a `linux/arm64` variant SHALL be refused by naming the variant that is missing.

#### Scenario: First command
- **WHEN** a user runs `nestlet run --rm -it alpine /bin/sh` after `nestlet daemon install`
- **THEN** a shell of an ARM64 Alpine opens in the user's terminal, follows its size, and leaving it deletes the machine

#### Scenario: Published port
- **WHEN** an SDK starts a machine with NAT and `forward: 8080` and the machine serves HTTP on port 8080
- **THEN** the endpoint in `machine.forward` answers on the Mac's loopback and is not open on its other addresses

#### Scenario: Image for x86-64 only
- **WHEN** a user runs an image that has only `linux/amd64`
- **THEN** the command fails naming the missing `linux/arm64` variant and leaves no machine

### Requirement: Machines outlive a macOS host
A machine kept by a macOS host SHALL keep its ID, name and disk when the host stops, the user logs out or the Mac restarts. It SHALL then be listed as `stopped` and boot again with `nestlet start`.

#### Scenario: Restart of the Mac
- **WHEN** a user writes a file in a kept machine, restarts the Mac, logs in and runs `nestlet start box` and `nestlet exec box cat /marker`
- **THEN** the file has the content written before the restart

### Requirement: Host started by launchd
`nestlet daemon install` SHALL register `nestletd` as a launch agent of the current user, start it now and at each login, and be safe to repeat. `start`, `stop`, `restart`, `status` and `logs` SHALL act on that agent. `stop` SHALL let the host stop its machines in order and SHALL keep it stopped until `start` or the next login.

#### Scenario: Install and use
- **WHEN** a user runs `nestlet daemon install` on a supported Mac
- **THEN** no password is asked, `nestlet daemon status` reports `RUNNING`, and the command prints the socket path for the SDKs

#### Scenario: Repeated install
- **WHEN** the command runs again after a newer version was installed
- **THEN** it warns that running machines stop, restarts the agent with the new version, and the kept machines are still listed

#### Scenario: Stop with running machines
- **WHEN** a user runs `nestlet daemon stop` with a machine running
- **THEN** the command warns about it, the machine stops, no process of the host remains, and `status` reports `STOPPED`

#### Scenario: The host does not start
- **WHEN** `nestletd` exits while starting
- **THEN** the command exits nonzero with the host's own error instead of claiming success

### Requirement: Locations on macOS
A macOS host SHALL use the XDG locations of a Linux user host, with the usual `$HOME` fallbacks. Without `XDG_RUNTIME_DIR` its socket SHALL be `run/host.sock` in its state directory, in a directory of mode 0700. A location where that socket would not fit the system's limit for socket paths SHALL be refused at start, naming the path and the limit, and one where only a machine's own socket would not fit SHALL work.

#### Scenario: Default socket
- **WHEN** a host and a CLI start on a Mac with no configuration
- **THEN** both use `~/.local/state/nestlet/run/host.sock` and the CLI finds the host

#### Scenario: Path too long
- **WHEN** `XDG_STATE_HOME` is so long that the host's socket would not fit
- **THEN** the host exits at start naming the path and the limit, and no machine fails later for that reason

### Requirement: Nothing outlives a dead macOS host
When a macOS host ends for any reason, including being killed, every virtual machine and helper process it started SHALL end without waiting for another host to start.

#### Scenario: Host killed
- **WHEN** `nestletd` is killed with SIGKILL while two machines run and a kept one is stopped
- **THEN** within 10 seconds no helper process of theirs remains, and the host started next lists the stopped one and deletes the two that ran, as on Linux

### Requirement: Unavailable features on macOS
A macOS host SHALL refuse shared directories, snapshots and forks of any kind, system disks, `build` and bridges before creating anything, naming the feature and macOS, and SHALL NOT declare them as capabilities. The CLI SHALL refuse a system host and `nestlet update` the same way; for `update` it SHALL name the installer.

#### Scenario: Shared directory
- **WHEN** a user runs `nestlet volume create code --path ./code` or `nestlet run --volume code:/code alpine`
- **THEN** the command fails saying that shared directories are not available on macOS, and no volume or machine is left

#### Scenario: SDK asks what is available
- **WHEN** a client reads the capabilities of a macOS host
- **THEN** snapshots, directory volumes, system disks and bridges are reported as unavailable and NAT as available

#### Scenario: Update
- **WHEN** a user runs `nestlet update`
- **THEN** it changes nothing, exits nonzero and prints the installer command

### Requirement: SDKs reach the macOS host
The TypeScript, Go and Python SDKs SHALL work with a macOS host when given its socket. Without one, the embedded runtime SHALL keep failing on macOS as an unsupported platform and SHALL name `nestlet daemon install` and the socket option.

#### Scenario: Socket given
- **WHEN** a program sets `NESTLET_SOCKET` to the path printed by `nestlet daemon install` and starts a machine
- **THEN** the machine runs on the installed host

#### Scenario: No socket given
- **WHEN** a program starts a machine on a Mac without a socket
- **THEN** it fails with the typed unsupported-platform error, whose message says how to install a host and pass its socket
