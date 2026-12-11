# Nestlet repository foundations

This workspace contains the `workspace-inventory` repository tool and the non-publishable `nestlet-runtime`, `nestlet-protocol` and `nestlet-agent` crates, registered with Nestlet maintainers as accountable owner in `architecture-policy.json`. The runtime prepares private per-instance resources, starts QEMU and waits for a guest readiness message; an explicit bounded transition negotiates versioned control with the agent and permits guest process execution. This does not establish a security boundary or offer a stable public API. An owner is a role, not evidence of human review or an established review platform. Add a member only for a real responsibility and register its Cargo package name, classification and owner.

## Prerequisites and checks

Use Rust 1.99.1 with rustfmt and clippy, pinned in `rust-toolchain.toml`, the committed `Cargo.lock`, and `protoc` 36.2 for generated protocol bindings. Set `PROTOC` to its executable if it is not on `PATH`; for reproducible agent and control fixture builds, use the separately pinned build environment in the [control fixture instructions](crates/nestlet-runtime/tests/fixtures/control/README.md), rather than assuming host tool versions pin their libraries. Install the toolchain and components locally with rustup for the checks below; dependency acquisition requires registry access or an existing Cargo cache. The explicit `rustup run` prevents environment variables and tool-manager shims from overriding the selected version. Run from the repository root:

```sh
rustup run 1.99.1 cargo fmt --all -- --check
rustup run 1.99.1 cargo check --workspace --all-targets --locked
rustup run 1.99.1 cargo clippy --workspace --all-targets --locked -- -D warnings
rustup run 1.99.1 cargo test --workspace --locked
rustup run 1.99.1 cargo run --locked -p workspace-inventory -- Cargo.toml architecture-policy.json
rustup run 1.99.1 cargo run --locked -p workspace-inventory -- --json Cargo.toml architecture-policy.json
```

## QEMU lifecycle smoke

The opt-in smoke starts a real disposable Linux guest with QEMU/KVM, waits for its versioned readiness message, then stops and reaps only its own QEMU child and verifies removal of the instance directory and preservation of the base image. Readiness covers the guest service only, not applications, networking or isolation. See [the fixture instructions](crates/nestlet-runtime/tests/fixtures/guest/README.md) for verified inputs, construction and host prerequisites.

From the repository root, with the fixture already built:

```sh
NESTLET_QEMU_SMOKE_FIXTURE=/absolute/path/to/fixture \
  rustup run 1.99.1 cargo test -p nestlet-runtime --test real_qemu real_qemu_guest_ready_and_owned_cleanup --locked -- --ignored --nocapture
```

The smoke is ignored by ordinary workspace tests. Explicitly invoking it without the fixture variable, required files or checksums, `qemu-system-x86_64`, `qemu-img`, `sha256sum`, or accessible `/dev/kvm` fails rather than reporting a pass. It uses KVM and `-cpu host`; the host CPU must support the instructions used by the fixture's statically linked `/init`. Abrupt controller death and cross-process recovery are not covered.

On Linux 7.3.8-1-cachyos x86-64 with QEMU and qemu-img 11.1.4 and Rust 1.99.1, the smoke passed using the fixture identified by the checksums in its instructions. Other hosts, operating systems, accelerators and guest binaries remain unverified.

A separate [versioned control fixture](crates/nestlet-runtime/tests/fixtures/control/README.md) boots the guest agent and provides a controlled executable for process tests. Its optional control smoke is `NESTLET_CONTROL_SMOKE_FIXTURE=/absolute/path/to/fixture rustup run 1.99.1 cargo test -p nestlet-runtime --test real_qemu real_qemu_guest_control --locked -- --ignored --nocapture`; replace the test name with `real_qemu_guest_process_execution` to exercise process execution. These tests are not part of ordinary tests. A successful transition is control readiness only; a transition is attempted once and subsequent calls return an error, not a connection-health result. The runtime owns its control worker and Tokio runtime; callers need not provide one. The synchronous transition can also be called from async code, but blocks that caller until completion or its deadline.

## Internal guest networking

Networking is opt-in in the unstable Rust runtime API. Set `WorkspaceConfig::network`
to `None` for the default disconnected guest, or to `Some(NetworkConfig { forwards })`
to attach QEMU user-mode networking and a virtio NIC. `forwards` may be empty.
Each `TcpForward { host, guest }` uses `std::net::SocketAddrV4`: `host` must
be an IPv4 loopback address, and both ports must be nonzero. `guest` is the
guest's configured IPv4 address and TCP service port. Rules are fixed before
startup; the runtime does not allocate host ports.

```rust
use nestlet_runtime::{NetworkConfig, TcpForward};

let network = NetworkConfig {
    forwards: vec![TcpForward {
        host: "127.0.0.1:18080".parse().unwrap(),
        guest: "10.0.2.15:8080".parse().unwrap(),
    }],
};
// Assign Some(network) to WorkspaceConfig::network before Workspace::start.
```

Validation happens before instance resources are created. QEMU binds the
requested listener itself; no temporary reservation is used. A collision or
other QEMU setup failure fails startup, includes the configured rules and QEMU
diagnostics, and uses the ordinary owned-child cleanup and retry reporting.
After successful guest readiness, `workspace.forwarded_endpoints()` returns
the configured host listeners in rule order. This records successful startup,
not live listener health after QEMU exits, nor guest network or application
readiness. Callers must check their own service separately. `stop()` terminates
the owned QEMU and releases its listeners; an unconfirmed cleanup is an error.

The guest must configure the NIC, address, route and resolver itself. The
controlled network fixture uses `10.0.2.15/24`, gateway `10.0.2.2` and resolver
`10.0.2.3`; other images need their own configuration. User-mode networking
provides connectivity, not a firewall or enforced proxy, and the guest-visible
host may expose host services. IPv6 forwarding, wildcard host binds, automatic
port allocation, Docker and other host platforms are not established here.

The controlled fixture reports detected network setup failures using a fixed
serial marker. During startup the runtime discards other serial data and
recognizes that marker, but this cooperative signal is not network readiness:
other guests may not emit it, and an absent `eth0` in the fixture remains
indistinguishable from an intentionally disconnected guest.

The ignored real-QEMU networking tests require the control fixture augmented
with `/network-client`, accessible KVM and QEMU, and available host forwarding
ports 38191–38192. The [fixture instructions](crates/nestlet-runtime/tests/fixtures/control/README.md#local-real-guest-network-tests)
give the offline construction recipe, prerequisites, checksums and commands.
The tests own their local servers, collision listener and QEMU children. The
forwarding test checks an absent service, an HTTP guest API, a collision, two
VMs and cleanup. The other test checks controlled DNS, direct and proxied HTTP
and HTTPS, including CA and hostname verification and a negative hostname case.
A TLS `bad certificate` message from the server is expected in that negative
case; the test must still report success.

On Linux 7.3.8-1-cachyos x86-64 with QEMU 11.1.4 and Rust 1.99.1, these
tests and the separate default-resolver test passed with the fixture and hashes
recorded in those instructions. The latter uses private user, network and mount
namespaces, a private loopback DNS server and a private resolver configuration;
it verifies the guest default resolver and QEMU DNS forwarding in that isolated
setup only, without changing host DNS or firewall settings. The Go client
demonstrates cooperative proxy behavior for that client, not arbitrary clients,
compulsory proxying, Docker, general security or other platforms.

### Cooperative proxy settings

Set `WorkspaceConfig::proxy` to `Some(ProxyConfig { http, https, no_proxy })`,
where each field is `Option<String>`, and set `ProcessRequest::use_proxy` to
`true` for each process that should receive them. For example, a proxy bound
on a guest-reachable host interface may be configured as
`http: Some("http://10.0.2.2:3128".into())`; guest `127.0.0.1` refers to
the guest, not the host. Configure host binding and access separately.

For each configured field the runtime adds both conventional uppercase and
lowercase names (`HTTP_PROXY`/`http_proxy`, `HTTPS_PROXY`/`https_proxy`,
`NO_PROXY`/`no_proxy`) unless the explicit process environment contains any
ASCII case variant of that name. In that case it adds neither variant: explicit
entries, including mixed-case names, empty values and duplicates, remain
unchanged and in order. Duplicate exact keys are passed through to the guest;
the agent's environment builder uses the last occurrence. Different-case keys
remain distinct, and applications decide which spelling to honor. Other
environment entries are unchanged. Without opt-in or workspace settings nothing
is injected; host proxy variables are never copied.

Settings are cooperative: applications may ignore them, and they do not
control DNS or arbitrary TCP/UDP traffic. They do not configure a Docker daemon,
registry access, containers or builds; those need separate configuration.
Proxy URLs may contain credentials: configuration and process-request Debug
output hide environment values. When a nonempty proxy environment value is sent
to the agent (including an explicit value), start, stream and stop errors retain
their type and status code but suppress remote diagnostic text, which could
contain partial or encoded credentials. Without such a value, diagnostics are
unchanged. Guest application output and callback errors are not redacted; do
not print credentials there.

## Internal guest process usage

The following uses the unstable internal Rust interface, not a stable SDK. Given a workspace already started with `Workspace::start` and the process-capable control fixture, it starts that fixture's `/process hold`, requests its termination and observes the result. The caller still owns the workspace and must explicitly call `workspace.stop()` to report VM cleanup; dropping it is best effort. This function can be placed in a Rust target that depends on `nestlet-runtime` and type-checked without booting a VM.

```rust
use std::{io, time::Duration};
use nestlet_runtime::{LogMode, ProcessOutcome, ProcessRequest, Workspace};

fn run(workspace: &mut Workspace) -> io::Result<ProcessOutcome> {
    workspace.enable_control(Duration::from_secs(10))?;
    let process = workspace.spawn(
        ProcessRequest {
            argv: vec!["/process".into(), "hold".into()],
            cwd: "/".into(),
            env: vec![],
            use_proxy: false,
        },
        LogMode::Inherit,
        Duration::from_secs(10),
    )?;
    if !process.stop(Duration::from_secs(10))? {
        return Err(io::Error::other("guest termination not confirmed"));
    }
    Ok(process.wait())
}
```

`argv` contains the executable and arguments; there is no implicit shell. `cwd` is a nonempty guest directory; the agent clears the inherited environment and supplies only `env`. Guest stdin is null. A successful `spawn` acknowledges a start, not application readiness; invalid executable or directory is rejected. Its timeout bounds the start acknowledgement, not execution: a timeout or transport failure can leave the start outcome uncertain. Control negotiation is also bounded and cannot be retried on the same workspace.

`LogMode::Inherit` (also its default) forwards bytes to the corresponding host stdout and stderr. `Ignore` discards both in the guest. `Callbacks { stdout, stderr }` takes two separately configured `Box<dyn FnMut(&[u8]) -> io::Result<()> + Send>` sinks, installed before start. They receive arbitrary bytes in stream order, including non-UTF-8; there is no total ordering between streams. Sink errors or panics produce `OutputFailure` and request best-effort termination. There is no built-in output collector: a callback that collects bytes must impose its own limit and return an error rather than silently truncate.

The guest permits at most 32 registered executions and 32 open process streams, and the host at most 32 simultaneous observations. Guest output frames are at most 8192 bytes and the per-execution event queue has 16 entries plus a reserved terminal event; a full queue causes an output failure and a stop request rather than unbounded buffering. The terminal event follows queued output even if the reader resumes after the execution slot is released, provided the control channel remains connected. An unread stream retains one of the 32 stream slots until it is closed or drained, so new starts can be rejected when all stream slots are occupied. Transport and OS buffers also exist. A slow or blocked callback can delay `wait`, retain an observation slot and prevent that observer from making progress; it is not forcibly interrupted. After the leader exits, a pipe still held open is allowed one second to drain, then output is reported incomplete.

`Process::wait` consumes the handle and has no timeout: `Exited(ExitStatus::Code(n))` or `Exited(ExitStatus::Signal(n))` confirms the reported exit and completed output delivery, while `OutputFailure` and `Uncertain` do not. In particular, loss of the control stream does not invent an exit status. Dropping an un-waited handle abandons observation and requests a best-effort stop with a five-second RPC deadline; it does not confirm termination. An output failure similarly does not confirm that the process stopped.

`Process::stop(timeout)` is synchronous and requests termination only of that execution. `Ok(true)` confirms that the guest reaped its group leader and group signalling reported no errors; `Ok(false)`, timeout, concurrent stop or transport error does not establish termination. The guest starts each execution in a separate guest process group, sends SIGTERM and then SIGKILL after one second, and retains the leader unreaped until after the final signal. This does not prove that every descendant has disappeared: descendants can leave the group or remain in uninterruptible sleep. Calling `stop` does not replace `wait` for the output and exit outcome.

The recorded real-guest process smoke on Linux x86-64, QEMU/KVM 11.1.4 and Rust 1.99.1 exercised binary stdout/stderr, explicit context, invalid starts, independent long-lived processes and owned VM cleanup with the process fixture; its exact fixture and historical result are recorded in the [change design](openspec/changes/archive/2026-12-11-guest-process-execution/design.md). It does not establish complete descendant cleanup or other platform support. Host unit tests use a simulated protocol server, and agent unit tests simulate group signals; those results are not real-guest evidence.

The runtime does not yet manage OCI images or containers, recover instances after a controller crash, or provide a stable SDK. Shutdown forcibly terminates the owned guest; its writable overlay is disposable. A cleanup timeout reports incomplete cleanup and retains state for a retry rather than claiming success.

Instance directories require exclusive use: external processes must not rename, replace or modify them during their lifecycle. Cleanup checks the directory's identity before removal and reports a mismatch instead of deleting a previously substituted directory. That check and removal are not atomic; it does not prevent a concurrent external substitution after the check.

Verification on that host used `bash scripts/test-verify.sh && bash scripts/verify.sh local`: formatting, compilation, Clippy, 26 Rust tests, dependency bans, OpenSpec validation and the architecture check passed. The ordinary suite ignored the real-VM test; the opt-in command above passed separately. Running that command with `env -u NESTLET_QEMU_SMOKE_FIXTURE` failed as expected with the missing-variable diagnostic. The simulated verification fixtures do not establish integration approval.

## Architecture policy

The evaluation in `tool-evaluation/README.md` found that neither arch-lint nor cargo-deny demonstrated the directed, kind-specific workspace policy and registration checks. The existing inventory tool therefore checks only those gaps using locked Cargo metadata; cargo-deny remains responsible for the separate external dependency bans policy. No additional generic linter is selected.

`architecture-policy.json` is a strict version 1 object with `version`, `packages`, `allow` and `exceptions`. Each package has exactly `name` (the unique Cargo package name), `classification` and `owner`. Each allow has exactly `from`, `to`, `kind` (`normal`, `dev` or `build`) and `target`: `null` for an unconditional dependency or the exact target condition string reported by Cargo metadata, such as `"cfg(windows)"`. For example, `{"from":"alpha","to":"beta","kind":"normal","target":"cfg(windows)"}` permits only that particular edge, not an unconditional or Unix edge. Relationships are directed and absent permissions are denied. Each exception has exactly `rule` (`ARCH-DENIED-EDGE`), `from`, `to`, `kind`, `target`, `owner`, `reason`, and `expires` (Gregorian `YYYY-MM-DD`, valid through that UTC date). Empty text, wildcards, unknown fields, duplicates, unknown references and conflicting permissions are rejected. Unused permissions and exceptions are violations in the analyzed configuration. An exact current exception produces a pending-human-review warning; it is not approval. Integration requires verifiable human approval through a configured review platform; none exists, so exceptions are not authorized for integration.

The checker runs `cargo metadata --format-version 1 --locked` with default features and no platform filter. It examines resolved direct dependencies between workspace package identities, including renamed dependencies and the reported normal/dev/build kinds and target conditions without a target filter. Target conditions are compared as exact metadata strings, not evaluated for logical equivalence. It does not evaluate inactive optional dependencies, feature combinations other than the default, declarations absent from Cargo's resolution, external dependency policy, source semantics, build-script or proc-macro behavior. It does not offer feature or target selection; permissions needed only outside this configuration appear stale. It requires Cargo, locked dependencies and, when exceptions exist, a correct system UTC clock. Missing or invalid inputs are analysis errors, not passes.

JSON output is a versioned object with `format_version: 1`, `outcome` (`success`, `violation`, `analysis_error`), `context` and `findings`. Each finding contains `rule`, `severity`, `subject`, `message`, `remediation` and `context`; the human rendering uses the same fields. Findings are sorted by rule then serialized subject. Exit statuses are 0 for success (including pending-review warnings), 1 for policy violations, and 2 for analysis errors. Rule identifiers and this schema are the machine contract; changes require an explicit compatibility decision.

These commands exercise the local host and default feature selection only; they do not establish a supported platform matrix, portability, isolation or runtime behavior. The initial local environment is Linux. `--all-targets` refers to Cargo target types, not all platform triples. Missing tools, metadata, or locked dependencies are failures, not passes.

## Dependency policy

`cargo-deny` 0.22.3 is the selected pinned tool for the initial dependency bans check; `deny.toml` denies wildcard dependencies and warns about multiple versions. It does not impose a complete dependency policy. Install the exact release into a new isolated directory, not globally (requires network and build prerequisites):

```sh
TOOLS="$(mktemp -d)"
CARGO_HOME="$TOOLS/cargo-home" CARGO_TARGET_DIR="$TOOLS/target" \
  rustup run 1.99.1 cargo install --locked --root "$TOOLS" --version 0.22.3 cargo-deny
"$TOOLS/bin/cargo-deny" --version  # must report 0.22.3
RUSTUP_TOOLCHAIN=1.99.1 "$TOOLS/bin/cargo-deny" deny --locked check bans
```

A missing or wrong-version tool means the check is not verified. Advisory checks are **not verified**: no advisory database source, freshness requirement or reviewed policy is established. License checks are **not verified**: the project license and dependency license policy have not been decided. Do not report either as passing; selecting a project license, reviewing allowed dependency licenses and establishing advisory data/freshness are prerequisites. Dependency bans do not establish dependency safety.

## Baseline verification

Before the architecture checker was extended, the local Linux baseline passed formatting, compilation, Clippy, its then-current inventory tests and inventory check under Rust 1.99.1; `cargo-deny` 0.22.3 passed `deny --locked check bans`. Those historical results do not verify the current checker. The checks used the host and default features; they do not establish coverage for other targets or feature combinations. Advisory and license checks were not run for the reasons above.

## Local verification and CI contract

The required verification sequence uses Bash, jq, rustup with Rust 1.99.1 and its rustfmt and clippy components, cargo-deny 0.22.3, and OpenSpec CLI 2.3.0. Install the pinned cargo-deny as above. Install OpenSpec in a separate directory with Node.js >= 22.20.0 and npm (network required):

```sh
TOOLS="$(mktemp -d)"
npm install --prefix "$TOOLS" --save-exact @fission-ai/openspec@2.3.0
export PATH="$TOOLS/node_modules/.bin:$PATH"
openspec --version  # must print 2.3.0
```

Keep the cargo-deny installation's `bin` directory on `PATH` too. This pins the CLI release, not its complete npm transitive dependency graph or binary provenance. From the repository root run:

```sh
bash scripts/test-verify.sh && bash scripts/verify.sh local
```

The first command tests the verification runner in an isolated temporary directory using simulated tools; it is not evidence that real tools ran. The second runs real formatting, locked compilation, Clippy, workspace tests (including architecture fixtures), dependency bans, `openspec validate --all --strict --no-interactive`, and the real architecture checker in JSON mode. It checks pinned versions and fails on missing prerequisites, failures or interruption. The checker may locally succeed with a visible pending-review warning; this is not approval. OpenSpec validation checks artifact validity, not implementation conformance. The supported analysis scope and exclusions are described above. These commands do not run the ignored real-VM smoke or verify isolation, license, advisory, other platforms or other feature configurations.

For a future integration job, run both required commands with `integration` instead of `local`:

```sh
bash scripts/test-verify.sh && bash scripts/verify.sh integration
```

Integration mode always exits nonzero after the automated checks, even with no exceptions: no review platform or verifiable human approval is available. A pending exception is also reported. When a platform exists, an authorized human must configure required checks and actual review enforcement with verifiable approval evidence; local files, environment variables, bots and test fixtures cannot supply that evidence. The job must preserve tool versions and diagnostics, require successful completion of both commands and review enforcement, and treat missing, skipped, cancelled or interrupted required checks as non-success, not as optional or passed. Report the host and feature scope and explicitly identify unexercised platforms and configurations. No CI or review platform, branch protection, or review integration is currently configured.

## Current verification status

On the local Linux host, an earlier baseline of `bash scripts/test-verify.sh` passed its isolated simulated success, failed-check, unavailable-tool and review cases. With cargo-deny 0.22.3 and OpenSpec 2.3.0 on `PATH`, `bash scripts/verify.sh local` passed the then-current Rust checks, nine tests, dependency bans, OpenSpec validation and architecture check. The interruption path has not been tested. That baseline did not verify CI execution, review approval, VM behavior, isolation, license, advisory, other platforms or other feature configurations.

The same host also ran `bash scripts/verify.sh integration` and observed the expected nonzero result because review cannot be verified. The pinned analyzer comparison in `tool-evaluation/run.sh` passed its fixture and failure-path assertions; its tool versions and invocation are documented in `tool-evaluation/README.md`.
