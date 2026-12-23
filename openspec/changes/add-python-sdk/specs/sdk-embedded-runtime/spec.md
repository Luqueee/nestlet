# Spec Delta

## MODIFIED Requirements

### Requirement: In-process SDK runtime
The TypeScript, Go and Python SDKs SHALL, by default and lazily on the first operation, load and call their version-matched Rust runtime in the application's process. Embedded mode SHALL NOT launch `nestletd`, use an SDK-to-daemon socket, or run a loopback gRPC host. QEMU and necessary helpers MAY run as owned child processes. Importing, creating and closing an unused client SHALL start no runtime process or VM.

#### Scenario: Start without a daemon
- **WHEN** an application starts a machine with a supported embedded SDK and no daemon or Nestlet executable is installed or running
- **THEN** the machine starts through the Rust runtime inside the application process, without launching or contacting `nestletd`

#### Scenario: A system daemon is present
- **WHEN** a shared daemon or `nestletd` on PATH is older than the SDK and the application uses the default client
- **THEN** the SDK uses its embedded runtime and does not connect to, restart or upgrade that daemon

#### Scenario: Explicit external host
- **WHEN** the application explicitly selects an existing host through a supported connection mechanism
- **THEN** SDK operations use that host, preserve its existing transport and lifecycle semantics, and do not start an embedded runtime

### Requirement: Local execution preserves SDK semantics
Embedded execution SHALL preserve applicable existing SDK operation semantics, validation, error categories, streams and capability checks, in every SDK. An operation that inherently requires its resources to outlive the ephemeral runtime SHALL fail explicitly rather than silently persisting or reporting fake success. Explicit external-host behavior SHALL remain available.

#### Scenario: Machine lifecycle
- **WHEN** a client starts, executes a command in, stops and restarts a machine within its lifetime
- **THEN** execution results and writable disk state follow the existing machine contract until destruction or client shutdown

#### Scenario: Explicit NAT networking
- **WHEN** a caller starts a system machine with NAT in a runtime that reports that capability
- **THEN** the guest receives a usable default network route for its lifetime

#### Scenario: Detached machine without persistence
- **WHEN** a caller requests a detached machine that must outlive the embedded runtime
- **THEN** the operation fails with an actionable error before creating a machine or durable state

### Requirement: Shared versioned native contract
Embedded SDKs SHALL invoke shared Rust application behavior through a narrow versioned C ABI. The TypeScript Node-API, Go/cgo and Python adapters SHALL use that contract without duplicating runtime rules. The ABI SHALL define version compatibility, handle and buffer ownership, asynchronous completion, cancellation, stream backpressure, errors and shutdown. An incompatible binding or native library SHALL fail before executing an operation.

#### Scenario: An incompatible native binding
- **WHEN** an SDK loads a native library with an incompatible ABI version
- **THEN** initialization fails with an actionable error before starting a VM or contacting a daemon

#### Scenario: Shared behavior across transports
- **WHEN** embedded and explicitly selected external-host SDKs perform the same supported operation
- **THEN** shared application validation, results and error reasons follow the same contract while external authorization checks remain enforced

### Requirement: Safe language bindings
The Node-API, C/Go and Python bindings SHALL preserve native resource ownership across asynchronous calls, cancellation and repeated close; SHALL NOT unwind a Rust panic through a foreign ABI; SHALL NOT retain invalid foreign memory or invoke callbacks after disposal; and SHALL keep the event loop of Node and of Python's `asyncio` responsive while VM operations wait.

#### Scenario: Concurrent cancellation and close
- **WHEN** an application cancels an in-flight operation and closes the runtime concurrently
- **THEN** it receives a deterministic outcome or explicit cleanup error without use-after-free, double release or late callback
