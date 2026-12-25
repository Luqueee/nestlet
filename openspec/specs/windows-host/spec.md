# windows-host Specification

## Purpose

Let one user of Windows 11 run Nestlet machines on the hypervisor that Windows includes, without WSL2 or an administrator account for daily use, and say exactly what such a host does not offer.

## Requirements

### Requirement: Supported Windows systems
A Windows host SHALL run on Windows 11 x86-64 as the current user, on the QEMU that comes with Nestlet and the Windows Hypervisor Platform, never on software emulation. Without a usable hypervisor, `nestlet daemon install` and `nestletd` SHALL fail naming the feature, how to enable it as administrator and the restart it needs, and SHALL NOT enable it themselves. Documentation SHALL list the Windows builds and editions tested.

#### Scenario: Feature disabled
- **WHEN** a user runs `nestlet daemon install` with the Windows Hypervisor Platform disabled
- **THEN** it exits nonzero with the exact command that enables it, says that Windows must restart, and changes no Windows feature

#### Scenario: Feature enabled
- **WHEN** the feature is enabled and a standard user runs `nestlet daemon install`
- **THEN** it finishes without asking for administrator permission

### Requirement: Image machines on Windows
A Windows host SHALL pull `linux/amd64` images and run them as machines, with `run`, `exec`, `ps`, `start`, `stop`, `rm`, NAT and the loopback forward of the SDKs, with the meaning they have on Linux. A kept machine SHALL keep its ID, name and disk when the host stops, the user signs out or Windows restarts.

#### Scenario: First command
- **WHEN** a user runs `nestlet run --rm alpine uname -s` after `nestlet daemon install`
- **THEN** it prints `Linux`, exits with status 0 and the machine is deleted

#### Scenario: Published port
- **WHEN** the TypeScript SDK starts a machine with NAT and `forward: 8080` and the machine serves HTTP on port 8080
- **THEN** the endpoint in `machine.forward` answers on that computer's loopback and is not open on its other addresses

#### Scenario: Restart of Windows
- **WHEN** a user writes a file in a kept machine, restarts Windows, signs in and starts the machine
- **THEN** the machine has the same name and the file has the content written before

### Requirement: Terminals on Windows
An interactive process started from Windows Terminal or the classic console SHALL get a terminal that follows the window size and receives control keys and arrow keys. The CLI SHALL restore the console on every exit, including Ctrl-C and errors.

#### Scenario: Interactive shell
- **WHEN** a user runs `nestlet run --rm -it alpine /bin/sh`, resizes the window and presses Ctrl-C during `sleep 100`
- **THEN** `stty size` in the guest shows the new size, only the `sleep` ends, and after leaving the shell the console behaves as before

#### Scenario: Output to a file
- **WHEN** a command without a terminal writes bytes that are not text and its output is redirected
- **THEN** the file holds exactly those bytes, without converted line endings

### Requirement: Host started at sign-in
`nestlet daemon install` SHALL start `nestletd` for the current user now and at each sign-in, without showing a window, and be safe to repeat. `start`, `stop`, `restart`, `status` and `logs` SHALL act on that host. `stop` SHALL let the host stop its machines in order, and only the same user SHALL be able to ask for it.

#### Scenario: Terminal closed
- **WHEN** a user installs the daemon, starts a kept machine and closes the terminal
- **THEN** the host and the machine keep running

#### Scenario: Orderly stop
- **WHEN** a user runs `nestlet daemon stop` with a machine running
- **THEN** the command warns about it, the machine stops, no process of the host remains, and `status` reports `STOPPED`

#### Scenario: The host does not start
- **WHEN** `nestletd` exits while starting
- **THEN** the command exits nonzero with the host's own error instead of claiming success

### Requirement: Private files on Windows
A Windows host SHALL keep its state, logs, guest files and optional configuration under `%LOCALAPPDATA%\nestlet`, in directories that only the user, the system and administrators can open. It SHALL refuse to start when another user can write to them.

#### Scenario: Another user
- **WHEN** another standard user of the computer opens a file under that directory
- **THEN** Windows denies access

#### Scenario: Permissions opened by hand
- **WHEN** another user was given write access to the state directory and the host starts
- **THEN** it exits naming the directory and serves nothing

### Requirement: Nothing outlives a dead Windows host
When a Windows host ends for any reason, including being killed, every QEMU and helper process it started SHALL end without waiting for another host to start.

#### Scenario: Host killed
- **WHEN** `nestletd.exe` is ended from Task Manager while two machines run and a kept one is stopped
- **THEN** within 10 seconds no QEMU or helper process of theirs remains, and the host started next lists the stopped one and deletes the two that ran, as on Linux

### Requirement: Disk snapshots on Windows
A Windows host SHALL offer disk snapshots of image machines, starting machines from them and `fork`, with the meaning they have on Linux, including removal and what is kept after a restart.

#### Scenario: Snapshot and start
- **WHEN** a user installs a package in a machine, runs `nestlet snapshot box ready`, restarts the host and starts a machine from `ready`
- **THEN** the new machine has the package and `box` is unchanged

#### Scenario: Fork
- **WHEN** a user forks a running machine and changes a file in the copy
- **THEN** the original keeps its own file

### Requirement: Unavailable features on Windows
A Windows host SHALL refuse shared directories, memory snapshots, system disks, `build` and bridges before creating anything, naming the feature and Windows, and SHALL NOT declare them as capabilities. The CLI SHALL refuse a system host and `nestlet update` the same way; for `update` it SHALL name the installer.

#### Scenario: Shared directory
- **WHEN** a user runs `nestlet volume create code --path C:\code` or `nestlet run --volume code:/code alpine`
- **THEN** the command fails saying that shared directories are not available on Windows, and no volume or machine is left

#### Scenario: Memory snapshot
- **WHEN** a user runs `nestlet snapshot box s1 --memory`
- **THEN** it fails saying that memory snapshots are not available on Windows, and the machine keeps running

### Requirement: TypeScript SDK on Windows
The TypeScript SDK SHALL work on Windows with the endpoint of a Windows host given as its socket. Documentation SHALL say that the Go and Python SDKs and the embedded runtime are not supported on Windows.

#### Scenario: Endpoint given
- **WHEN** a Node program sets `NESTLET_SOCKET` to the endpoint printed by `nestlet daemon install` and starts a machine
- **THEN** the machine runs on the installed host

#### Scenario: No endpoint given
- **WHEN** a Node program starts a machine on Windows without an endpoint
- **THEN** it fails with the typed unsupported-platform error, whose message says how to install a host and pass its endpoint
