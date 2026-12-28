# Nestlet

Nestlet starts disposable Linux virtual machines from TypeScript, Python, Go or your terminal. Name an OCI image, run commands and services in it, read their output, and discard the machine or fork it. The runtime is written in Rust and is experimental.

[Documentation](https://luqueee.dev/docs/nestlet/) · [Install](https://luqueee.dev/docs/nestlet/installation/) · [Compatibility](https://luqueee.dev/docs/nestlet/compatibility/) · [Security](https://luqueee.dev/docs/nestlet/security/) · [For AI agents](https://luqueee.dev/docs/nestlet/ai-agents/) · [Releases](https://github.com/tinfra-dev/nestlet/releases)

```ts
import { Machine } from 'nestlet';

await using machine = await Machine.start({ image: 'alpine' });
const result = await machine.exec(['uname', '-a']);
console.log(new TextDecoder().decode(result.stdout));
```

| From | Install | Guide |
| --- | --- | --- |
| TypeScript | `npm install nestlet` | [TypeScript SDK](https://luqueee.dev/docs/nestlet/typescript/) |
| Python | `pip install nestlet` | [Python SDK](https://luqueee.dev/docs/nestlet/python/) |
| Go | `go get github.com/Luqueee/nestlet/sdks/go/src` | [Go SDK](https://luqueee.dev/docs/nestlet/go/) |
| Terminal | [install the CLI and a host](#run-a-command) | [Your first machine](https://luqueee.dev/docs/nestlet/first-machine/) |

On Linux x86-64 the SDKs carry the runtime and need only read and write access to `/dev/kvm` and unprivileged user namespaces. On an Apple Silicon Mac, and on Windows with the TypeScript SDK, install a host first and set `NESTLET_SOCKET`; the Go SDK takes the socket in `Dial`.

Use a local OCI image to supply a workload’s filesystem without making that image bootable. Nestlet boots a separate Linux guest with its own agent. Image preparation and VM startup do not run the image's `ENTRYPOINT` or `CMD`; callers choose when to execute a command.

**Status:** Tested locally on Linux x86-64 with QEMU/KVM. An experimental [macOS host](docs/runtime/README.md#macos-host) for Apple Silicon has run on one Mac (Apple M5, macOS 27.2.1). An experimental [Windows host](docs/runtime/README.md#windows-host) has run on Windows Server 2025 build 26100 in a virtual machine only; Windows 11 and physical computers have not been tested. The experimental [TypeScript SDK](sdks/typescript/README.md) is on npm as `nestlet`; the experimental [Go SDK](sdks/go/README.md) is tagged `sdks/go/v<version>`; the experimental [Python SDK](sdks/python/README.md) is on PyPI as `nestlet`; the guest assets `nestlet daemon install` downloads are in the [release](https://github.com/tinfra-dev/nestlet/releases) of the same version; the Rust crates are unpublished. There is no stable SDK or security guarantee for untrusted workloads.

[Try it locally](#try-it-locally) · [Run a command](#run-a-command) · [Runtime reference](docs/runtime/README.md) · [Contributing](#contributing)

## How it works

1. **Prepare a disk.** Nestlet verifies a local Linux/amd64 OCI layout and applies its layers inside a preparation VM. With a [shared cache](docs/runtime/README.md#reuse-a-prepared-disk), later runs verify and reuse the disk without booting that VM. Each instance writes to its own overlay.
2. **Start the guest.** QEMU boots the control guest. The host connects to the agent before requesting any workload. Guest readiness does not mean an application is listening.
3. **Run processes.** Start a command, stream stdout and stderr, and wait for an exit status or request a stop. Processes in the same workspace share files and guest loopback. External networking and host port forwarding are optional.
4. **Stop or export.** Stop the workspace to discard its overlay. To retain changes, flush and unmount the disk in the guest before [exporting a standalone disk](docs/runtime/README.md#disk-attachment-and-export).

## Try it locally

From the repository root, run the ordinary tests first. They do not start a VM. You need [Rust 1.99.1](rust-toolchain.toml), `protoc` 36.2 and access to the locked Cargo dependencies. Set `PROTOC` to the compiler path if it is not on `PATH`.

```sh
rustup run 1.99.1 cargo test --workspace --locked
```

The default tests include the [backend lifecycle conformance suite](docs/runtime/README.md#backend-conformance), which uses a scripted backend without `/dev/kvm`. Real guest cases are opt-in.

### QEMU lifecycle smoke

To boot a real VM, install `qemu-system-x86_64`, `qemu-img` and `sha256sum`, ensure your user can access `/dev/kvm`, then [build the readiness fixture](crates/nestlet-runtime/tests/fixtures/guest/README.md). Set the path below to its output directory.

```sh
NESTLET_QEMU_SMOKE_FIXTURE=/absolute/path/to/fixture \
  rustup run 1.99.1 cargo test --locked -p nestlet-runtime --test conformance \
  guest_ready_and_owned_cleanup -- --ignored --exact --nocapture
```

A pass means the guest reported ready, QEMU stopped, the instance directory was removed and the base disk stayed unchanged. To exercise process execution, use the [control guest](crates/nestlet-runtime/tests/fixtures/control/README.md) and [workspace integration tests](docs/runtime/README.md#workspace-integration-tests).

## Run a command

Install the static Linux x86-64 `nestlet` and `nestletd` from the latest release (into `~/.local/bin`, or `NESTLET_INSTALL_DIR`; `NESTLET_VERSION=0.2.0` picks a release; the download is checked against the release's SHA-256), then:

```sh
curl -fsSL https://github.com/tinfra-dev/nestlet/releases/latest/download/install.sh | sh
nestlet daemon install --user         # without root: a host for your user only
nestlet run -it alpine /bin/sh
```

On an Apple Silicon Mac, with Nestlet 0.7.3 or later, run the same installer and then `nestlet daemon install`, without `--user`. The [macOS host](docs/runtime/README.md#macos-host) section says what it has and what it lacks.

On Windows x86-64, `install.ps1` installs the programs and `nestlet daemon install` sets up the host. Releases 0.7.4 and later have a Windows build. The [Windows host](docs/runtime/README.md#windows-host) section gives the command and says what the host lacks.

`nestlet update` later installs the newest version of both programs and of the daemons on the machine. It asks before restarting a running daemon, because that stops its machines. On Linux, versions up to 0.7.0 do not have it: run `install.sh` again. It also works on macOS and Windows for an installation made by the installer; 0.7.4 and earlier lack it there, so run the installer once more. On Linux only, `nestlet update --branch NAME` installs a branch without a release, with a GitHub session. See [Updating](docs/runtime/README.md#updating).

To build them yourself instead, run `cargo build --locked -p nestlet-runtime --bins` and put both on `PATH`. Every release after v0.2.3 carries signed build provenance for its files: `gh attestation verify nestlet-<version>-x86_64-linux-musl.tar.gz --repo Luqueee/nestlet` (releases after v0.7.9: `--repo tinfra-dev/nestlet`). Host and SDK versions, and which work together: [Versioning](docs/development/README.md#versioning).

`nestlet daemon install` installs one [system host](docs/runtime/README.md#system-host) shared by the machine's users. From an unprivileged CLI it verifies the matching release's signed provenance, then requests sudo; GitHub CLI is not required. Run it only if you trust your installed CLI: a compromised CLI could change the commands it asks sudo to run. The matching signed release must exist; a development build without one cannot use automatic system installation.
 
`nestlet daemon install --user` needs no root and installs a host for your user alone. It downloads the guest assets for its own version (a kernel, an initramfs with a foreground-capable guest agent, a boot image and a blank disk) into `$XDG_DATA_HOME/nestlet/guest/<version>/`, checks them against the SHA-256 digests compiled into the binary, installs `nestletd.socket` and `nestletd.service` in `$XDG_CONFIG_HOME/systemd/user/` and starts the socket. systemd then starts the host on the first connection to `$XDG_RUNTIME_DIR/nestlet/host.sock`. It reports missing prerequisites and exits nonzero until they are available. `nestlet daemon install --user --linger` enables lingering; `--assets DIR` uses a local asset directory and `--no-units` skips systemd.

The host needs no configuration file and keeps its state under `$XDG_STATE_HOME/nestlet/`. An optional `host.json` sets limits and the like for the operator of a shared host (see the [host configuration](docs/runtime/README.md#host-grpc-wire-contract)). `nestlet run <image>` starts the image from the host's catalog and, when the catalog lacks it, the host pulls it (Docker Hub, anonymously, by default; see the registry policy there).

```sh
nestlet run                  # enter a new microVM: alpine with /bin/sh
nestlet run --network        # enable outbound networking and DNS for this run
nestlet run -it debian /bin/bash
nestlet run alpine           # pull alpine if missing, run its OCI ENTRYPOINT + CMD
nestlet run --rm alpine      # delete the microVM when the command ends
nestlet run --name box alpine sleep 1000
nestlet exec -it box /bin/sh # enter a microVM that is already running (ID or name)
nestlet stop box             # also: nestlet start box, nestlet rm [-f] box
nestlet ps                   # name, status, image, uptime and guest CPU/memory usage
nestlet list                 # same inventory
nestlet --host /path/to/host.sock ps   # another host (also NESTLET_HOST)
```

The CLI reads no configuration file: it connects to `--host`, else `NESTLET_HOST`, else the system host at `/run/nestlet/host.sock` when one answers, else `$XDG_RUNTIME_DIR/nestlet/host.sock`, and checks who owns the socket and its directory (root for the system socket, you for the user one). It never spawns a host (systemd may start one when the CLI connects). When nothing answers it says so and names `nestlet daemon install` and the foreground `nestletd`. Bare `nestlet run` is `nestlet run -it alpine /bin/sh`; for another image or shell, pass them. Like Docker, the microVM keeps running when the command ends: `run` prints `machine <id> keeps running: nestlet exec -it <id> /bin/sh to enter, nestlet rm -f <id> to remove` on stderr. Pass `--rm` to delete it instead when the command ends. Stopping the host (`systemctl --user restart nestletd.service`, a reboot) ends running processes, but keeps the disks of machines that `nestlet run` started without `--rm`: the next host lists them as `stopped` and `nestlet start` boots them again. A host that crashes can lose a running machine. `ps` does not include VMs on private SDK hosts. The CLI supports foreground mode only. PTY runs pass a valid local `TERM` (or `xterm` as a fallback); non-PTY runs do not add `TERM`.

Runs remain offline unless `--network` is provided before the image, for example `nestlet run -it --network debian /bin/sh`. With a compatible host and guest, this enables NAT (served by `passt`, which `nestlet daemon install` checks for) and DNS but no port forwarding. A networked VM reaches the outside, including the host's LAN addresses and the LAN, but not services that listen only on the host's loopback. Use trusted workloads; this is not an egress firewall.

### Daemon and shell completion

`nestlet daemon status` reports `READY` when the socket can activate the host, `RUNNING` when the daemon is running, and `STOPPED` when both units are inactive. Add `--verbose` for systemd unit states and `--user` for the user host. `nestlet daemon start`, `stop`, `restart` and `logs [--follow]` use the same scope. Stopping or restarting the host can interrupt or destroy running machines. Installation does not stop or disable `nestlet.socket` or `nestlet.service`; manage those units explicitly if present.

The release installer configures completion for Bash, Zsh and Fish found on `PATH`. Open a new shell session to use it. It stores Bash and Zsh scripts under `${XDG_DATA_HOME:-~/.local/share}/nestlet`, adds entries to `~/.bashrc` and `${ZDOTDIR:-$HOME}/.zshrc`, and puts Fish completion in `${XDG_CONFIG_HOME:-~/.config}/fish/completions/nestlet.fish`. Shells configured not to read their usual startup files need manual configuration.

Tab also offers machine names after `exec`, `start`, `stop`, `rm`, `snapshot` and `fork`: running machines for `exec` and `stop`, stopped ones for `start`. A name with characters a shell could interpret is offered as its ID. The names come from the host, so Tab can start an idle daemon through its socket, as `nestlet ps` does. If the host does not answer within a second, Tab offers only options.
 
For a source build, or to activate completion in the current shell, use the unprivileged CLI:

```sh
# Bash (bash-completion may be needed)
source <(nestlet completion bash)
# Zsh
autoload -Uz compinit && compinit
source <(nestlet completion zsh)
# Fish
nestlet completion fish | source
```

For future sessions with a source build, add the matching command to your shell's startup file.

`nestlet ps` shows name, status, image, uptime and guest CPU/memory consumption. Metrics are sampled inside running guests; `—` means unavailable, including for stopped guests or hosts that do not provide metrics. Redirected output is tab-separated and uncolored.

### Rust API

This Rust example assumes you have [attached a prepared workspace disk and enabled control](docs/runtime/README.md#explicit-execution-in-a-prepared-workspace). The image must contain `/usr/local/bin/node`.

```rust
use std::{io, time::Duration};
use nestlet_runtime::{LogMode, ProcessOutcome, Workspace, WorkspaceProcessRequest};

fn node_version(workspace: &Workspace) -> io::Result<ProcessOutcome> {
    let process = workspace.spawn_workspace(
        WorkspaceProcessRequest {
            argv: vec!["/usr/local/bin/node".into(), "--version".into()],
            cwd: None,
            user: None,
            env: vec![],
            use_proxy: false,
        },
        LogMode::Inherit,
        Duration::from_secs(10),
    )?;
    Ok(process.wait())
}
```

`LogMode::Inherit` sends the version to the host terminal. The ten-second deadline covers **startup**, not execution. `wait()` blocks until observation ends. For a service, keep the process handle and check application readiness separately.

## Agent skill

[`skills/nestlet`](skills/nestlet/SKILL.md) tells a coding agent with a shell how to test your project in a machine: copy it in, run the install and tests, copy results out and remove the machine. Install it from your project's directory:

```sh
npx skills add tinfra-dev/nestlet --skill nestlet
```

The agent needs a working Nestlet host, version 0.7.6 or later. A machine is not a secure sandbox for untrusted code.

## Runtime guide

| Goal | Start here |
| --- | --- |
| Prepare a disk from a local OCI layout | [Guest preparation, limits and cleanup](docs/runtime/README.md#guest-oci-preparation) |
| Choose a user, command or working directory | [Workspace execution](docs/runtime/README.md#explicit-execution-in-a-prepared-workspace) |
| Connect services inside a VM | [Loopback, devices, procfs and DNS](docs/runtime/README.md#linux-environment-and-dns) |
| Reach a service from the host | [Networking, forwarding and proxies](docs/runtime/README.md#guest-networking) |
| Run machines from system disks with the Go, TypeScript or Python SDK | [Machines guide](docs/machines/README.md): installation, ownership, network exposure, sensitive artifacts, rollback |
| Handle output, timeouts and termination | [Processes and logs](docs/runtime/README.md#boot-guest-processes-and-logs) |

Nestlet does not evict cached disks or recover instances after a controller crash. A workspace changes the process root and mount view, not its PID namespace. Use a trusted guest and trusted workloads.

## Contributing

The [runtime](crates/nestlet-runtime) owns instance resources and guest readiness. The [VMM crate](crates/nestlet-vmm) provides the QEMU backend and the [VZ backend](docs/runtime/README.md#vz-backend-linux-aarch64-guest-on-apple-silicon), which has run on one Mac only. The [agent](crates/nestlet-agent) runs inside the guest and speaks the [versioned protocol](crates/nestlet-protocol). QEMU tool overrides belong in the [backend configuration](docs/runtime/README.md#backend-configuration).

Read the [contributor instructions](AGENTS.md) and [OpenSpec changes](openspec/changes) before changing behavior. The [development guide](docs/development/README.md) covers tool versions, dependency rules and the architecture checker. With those tools installed, run:

```sh
npm --prefix sdks/typescript ci --ignore-scripts
cd scripts && bun test && bun run check
```

These checks do not run the opt-in QEMU tests or replace human review. The manual [real-VM verification](docs/development/README.md#real-vm-verification) runs them on a dedicated runner; none is currently registered.
