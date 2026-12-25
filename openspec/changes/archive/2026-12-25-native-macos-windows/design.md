# Design

## Usage

```sh
# macOS
curl -fsSL https://github.com/Luqueee/nestlet/releases/latest/download/install.sh | sh
nestlet daemon install
nestlet run -it alpine /bin/sh
```

```powershell
# Windows 11
irm https://github.com/Luqueee/nestlet/releases/latest/download/install.ps1 | iex
nestlet daemon install
nestlet run -it alpine /bin/sh
```

## Context

- The `vz` backend boots an ARM64 Linux guest and prepares images. It ran on one Mac (Apple M5, macOS 27.2.1). It has no network, and `HostConfig` gives it an empty service, so no host serves machines with it.
- `nestlet-runtime` does not compile on macOS today (11 errors). On Windows, `nestlet-protocol` compiles, `nestlet-vmm` gives 54 errors and `nestlet-images` 4; the runtime was not reached.
- The machine service already works through a backend trait. What ties it to Linux is around it: qcow2 disks, Unix sockets, `/proc`, systemd, `passt`.
- QEMU supports the Windows Hypervisor Platform (WHPX) with the same command line, disks and control protocols that Nestlet uses. WHPX cannot save a running guest, so memory snapshots are not possible there.
- The released guest boots and works on WHPX inside a Windows virtual machine (decision 1). Its speed on a real Windows computer is not known yet, and is the largest unknown left.

## Goals and non-goals

**Goals:** the first-version features of the proposal on both systems, with the isolation and cleanup promises that Linux users have; no change for Linux.

**Non-goals:** the list in the proposal. Performance targets are also out: the change measures boot time and records it, and promises nothing.

## Decisions

### 1. A short WHPX test comes first

Before any port, a throwaway Rust program ran the guest files of `v0.7.1-dev.2` on Windows with QEMU 11.1.4 from MSYS2, the version that the Linux engine pins. The system was Windows Server 2025 build 26100, in a Proxmox virtual machine with two cores and 3 GB. The program followed the steps of the runtime: it built the input disk from an Alpine image, prepared the image in a guest and started a machine from the result.

| Question | Result |
|---|---|
| Does the guest boot? | Yes, 10 of 10. `-cpu host`, `max`, `qemu64` and a named Skylake model all work, with WHPX's interrupt controller and with QEMU's. |
| Commands, disk and network | All work. The guest opened HTTPS connections, and 8 MiB read through a loopback forward had the right SHA-256. The network program was `gvproxy` 0.9.1, set to the addresses of decision 3. |
| Live disk snapshot | Works with the QMP commands that Nestlet uses. A second machine started from the snapshot while the first one kept writing. |
| Unix sockets | Control, QMP and network work. A `socket2` socket inside a tokio `TcpStream` carries the gRPC control channel. |
| `mke2fs -d` on NTFS | Fails as released. Its Windows code sizes file names with `d_reclen`, which MinGW always sets to 0, and takes files with more than one link for the same file, because MinGW gives every file the inode number 0. With a three-line patch the disk passes `e2fsck` and holds the same bytes as the source directory. |
| Standard user | All of it works without administrator rights. |
| Host killed | The job object ended QEMU. |

**The test does not answer speed.** The ten boots took 19.4 s (median), against 0.7 s with KVM on the Linux workstation:

- The first write to each page of guest memory cost about 0.8 ms: 128 MiB went to disk at 4.6 MB/s the first time and at 137 MB/s the second.
- The kernel's console messages took about half of the boot, which fell to 10 s with `quiet`.
- QEMU's software emulation booted in 5.5 s in the same virtual machine, faster than WHPX.

We think the cause is that every exit of the guest crosses two hypervisors, but only a computer that is not a virtual machine can show it. Nobody can take that measurement yet: the user has no such computer, and on 2026-12-24 asked for phase 5 without it. If the guest is also slow there, this design comes back for review with Hyper-V's Host Compute Service as the alternative. The macOS phases do not depend on the result.

### 2. QEMU on Windows, not a new backend

QEMU keeps one guest, one disk format and one set of snapshots for Linux and Windows. The Host Compute Service boots faster in other projects, but needs its own backend, VHDX disks, a different control channel and membership of a privileged group. WSL2 was rejected by the user.

### 3. A network helper of our own on `gvisor-tap-vsock`

`passt` only exists for Linux. `gvisor-tap-vsock` is the library behind Podman's network on both systems and speaks the protocols of QEMU and Virtualization.framework.

Its ready-made program, `gvproxy`, does not fit: it always serves an API on port 80 of the gateway with which **the guest can open ports on the host**, and without an explicit NAT table it maps an address to the host's `127.0.0.1`. The user already rejected QEMU's slirp for reaching `localhost`.

`nestlet-net` is a small Go program on the library, one process per machine:

- It takes a configuration on standard input: subnet, addresses, forwards. It serves no API, to the guest or to the host.
- Its address table has two entries, and both send to an address that never answers: `0.0.0.0` and the gateway. The library drops packets to `127.0.0.0/8` by itself but would send a UDP packet for `0.0.0.0`, which means `localhost` on macOS and Linux. It would also dial the gateway's address for a port that the gateway does not serve, and the host's own network may have a computer with that address.
- It listens for forwards only on `127.0.0.1`.
- It ends when its standard input closes: the host closes it with the machine, and the system closes it if the host dies. A datagram socket does not always report that its other end is gone.
- It also ends when it uses more than 1 GiB, and the machine stays without network until it starts again. The library keeps memory for each flow and link address of a guest without a limit: in the review of phase 3, 40,000 small packets took 1.1 GB in 3 seconds. The limit is that high because the library also keeps several MiB for a fast download: with a real Linux guest, 100 at once took 750 MiB (34 MiB with `passt`), and 200 at once still ended well. Dropping only new flows would keep the network, but needs a parser of hostile packets in our code.

The guest keeps `10.0.2.15/24` with gateway `10.0.2.2`. The library answers DNS only on the gateway, so the backend declares `10.0.2.2` as the resolver; the runtime already writes the resolver that the backend declares.

It compiles for Linux too, so its isolation tests run against real QEMU/KVM guests here. Linux hosts keep `passt`: replacing it would gain nothing and would need the same trust again.

Alternatives: `gvproxy` with a random API token (the port stays open to the guest and the default mapping remains one mistake away); Apple's own NAT device (gives the guest a route to the Mac and the local network, and no forwards); slirp (rejected).

### 4. How the machine reaches the helper

- macOS: the runtime creates a datagram socket pair and gives one end to `nestlet-vz-helper` and the other to `nestlet-net`. There is no path to protect.
- Windows: QEMU connects to a Unix socket in a private directory with `-netdev stream`. TCP on loopback is not used, because any user of the computer could connect first. The path of a socket has at most 107 bytes and a Windows program cannot inherit a connected one, as QEMU does on Linux. So a machine whose own directory is too deep, which every kept machine has, uses `%LOCALAPPDATA%\nestlet\run\<process>\<number>` for its sockets. The host deletes that directory with the machine, and the next host deletes those of a dead one.

### 5. Platform code behind one small module

Only what both systems really share moves into a `sys` module of `nestlet-vmm`: a local stream, starting and ending an owned process, private directories and files, file locks. Each has a Unix and a Windows version. Modules that only make sense on Linux (`passt`, bridges, confinement, the embedded runtime, the system host, virtiofs) are left out of the other builds with `cfg`, instead of getting versions that return errors.

A port of every Unix call one by one was rejected: over 700 places, and about 300 of them are Linux isolation that has no counterpart.

### 6. Disks on macOS stay raw

`QemuRuntime` becomes the machine service of both backends, and its disk steps go through the backend: QEMU keeps qcow2 with backing files, VZ clones raw files with `clonefile`. Clones share blocks on APFS, so a machine costs only what it changes. Virtualization.framework has no block-level snapshot of a running disk; that is why disk snapshots wait on macOS.

A state directory on another volume than the image cache cannot clone. The host refuses it at start.

### 7. The host as a user process

| | macOS | Windows |
|---|---|---|
| Starts at login through | a launch agent in `~/Library/LaunchAgents` | an entry in the user's `Run` registry key |
| Endpoint | `~/.local/state/nestlet/run/host.sock` | `\\.\pipe\nestlet-<user SID>` |
| Files | the Linux XDG locations | `%LOCALAPPDATA%\nestlet` |
| Orderly stop | `SIGTERM` from `launchctl bootout` | an event object only the user can open |
| Children end with the host | each helper exits when its connection to the host closes | a job object that ends its processes when it is closed |

- The host runs all the time after login instead of starting on the first connection. Socket activation in launchd needs its own interface and Windows has none; an idle host uses little. The change measures and records how much.
- A Windows service was rejected: installing one needs an administrator, and it would run outside the user's session.
- A scheduled task at sign-in was rejected because creating one can need an administrator.
- On Windows the job object also covers QEMU's children, and a host that cannot create it does not start.

### 8. A named pipe for the Windows API

Node cannot open Unix sockets on Windows, only named pipes, so the pipe is what lets the TypeScript SDK work. The pipe gets an access list with the user alone, refuses remote clients and must be the first of its name. The CLI checks who owns the pipe before sending anything: names of pipes are global, and another user could take the name first.

Go and Python would need a pipe client that their gRPC libraries do not include. They wait for demand.

### 9. One archive with everything

| Archive | Contents besides `nestlet`, `nestletd` and `nestlet-net` |
|---|---|
| `nestlet-<version>-aarch64-macos.tar.gz` | `nestlet-vz-helper`, `mke2fs`, ARM64 guest files |
| `nestlet-<version>-x86_64-windows.zip` | `qemu-system-x86_64`, `qemu-img` and their firmware (static, without DLLs of their own), `mke2fs`, x86-64 guest files |

- The guest files sit in `share/nestlet/guest/<version>` beside the programs, a place where the host already looks. `daemon install` then downloads nothing. The host checks them at start against the digests compiled into it.
- QEMU for Windows is built from the version and source that the Linux engine pins, with MinGW, in the container that builds the engine, without its graphical and text interfaces: the one from MSYS2 needs `OPENGL32.dll` and does not start on a Windows without desktop.
- `mke2fs` for Windows carries the patch of decision 1 and compiled with MinGW in a Linux container. It is called with `-t ext4`, because it takes the type from its program name and builds ext2 when that is `mke2fs.exe`.
- The guest build gains an ARM64 target with the options of the x86-64 kernel, from the recipe that booted on the M5.
- Files live in one directory per version. `~/.local/bin` holds links on macOS; on Windows the installer moves a running program aside, because it cannot be overwritten.

Installing QEMU through Homebrew, winget or MSYS2 was rejected: the host would depend on versions that Nestlet never tested.

### 10. Signing without paid certificates

The macOS helper needs the virtualization entitlement, which an ad hoc signature can carry; it already ran that way on the M5. macOS only blocks unsigned downloads that carry the quarantine mark, and `curl` does not add it. On Windows, SmartScreen may warn about a file downloaded with a browser. The archives carry the same signed build provenance as the Linux ones, and the documentation says how to check it.

### 11. Features that are missing fail early

The capabilities a host reports already gate most of them. The change only adds the operating system to the message, and the refusals of the CLI. SDKs need no change: a host without snapshots already answers with a typed error.

## Risks

- **WHPX is too slow on real computers.** The test of decision 1 could not measure it, and the user accepted to go on without the measurement. Nothing we publish promises a speed on Windows.
- **No Mac or Windows computer at hand.** GitHub's Apple Silicon runners do not support nested virtualization, so real macOS guests need the user's Mac. Without evidence the documentation does not list the platform as supported.
- **The network helper lets a guest reach the host.** Four tests attack it with a real guest: the gateway's ports, the host's loopback, forged packets and `0.0.0.0`. They run on all three systems.
- **A guest that stops reading keeps a core of a Mac busy.** While the datagram socket of the machine is full, the library sends again without a pause. This comes from reading the code: phase 4 tries it with a real guest.
- **Windows does not delete or rename open files.** Removing a machine and replacing an image file can fail where Linux succeeds. Tests delete machines right after they stop, and retries are not added unless a test shows the need.
- **A port changes Linux by accident.** Each phase moves code without changing behavior on Linux first, in its own commit, and runs the full Linux checks and the real guest tests.
- **CI gets slower.** The two new jobs run beside the others; the phase that adds them records their time.
- **Bigger releases.** The Windows archive carries QEMU. Its size is recorded and has no limit in this change.

## Rollout

Each phase is one pull request, and leaves Linux releasable:

1. WHPX test. Its result is written in this document.
2. The workspace compiles and passes its tests on macOS and Windows, with the CI jobs.
3. `nestlet-net`, tested with Linux guests.
4. macOS: host, installation and evidence. Published first as a development release.
5. Windows: backend and host.
6. Windows: installation, TypeScript SDK and evidence. Published first as a development release.

Development releases carry the new archives from phase 4, so real computers can test them before a stable release does. A stable release includes a platform's archive only when its evidence is recorded.

To go back, a release leaves out an archive; Linux is not affected. A user removes a host with `nestlet daemon stop` and by deleting the start entry and the directories, as documented.
