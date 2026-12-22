# sdk-embedded-runtime Specification

## Purpose

Define the runtime that the SDKs run inside the application process: its artifacts, lifetime, ephemeral state and native interface.

## Requirements

### Requirement: In-process SDK runtime
The TypeScript and Go SDKs SHALL, by default and lazily on the first operation, load and call their version-matched Rust runtime in the application's process. Embedded mode SHALL NOT launch `nestletd`, use an SDK-to-daemon socket, or run a loopback gRPC host. QEMU and necessary helpers MAY run as owned child processes. Importing, creating and closing an unused client SHALL start no runtime process or VM.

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
Embedded execution SHALL preserve applicable existing SDK operation semantics, validation, error categories, streams and capability checks, for both TypeScript and Go. An operation that inherently requires its resources to outlive the ephemeral runtime SHALL fail explicitly rather than silently persisting or reporting fake success. Explicit external-host behavior SHALL remain available.

#### Scenario: Machine lifecycle
- **WHEN** a client starts, executes a command in, stops and restarts a machine within its lifetime
- **THEN** execution results and writable disk state follow the existing machine contract until destruction or client shutdown

#### Scenario: Explicit NAT networking
- **WHEN** a caller starts a system machine with NAT in a runtime that reports that capability
- **THEN** the guest receives a usable default network route for its lifetime

#### Scenario: Detached machine without persistence
- **WHEN** a caller requests a detached machine that must outlive the embedded runtime
- **THEN** the operation fails with an actionable error before creating a machine or durable state

### Requirement: Import a system disk into an embedded runtime
Embedded clients SHALL import a caller-selected QCOW2 file, ID and role through a read-only descriptor and return a system-disk reference owned by that runtime. The runtime SHALL validate a volatile copy before publication without modifying the source or accepting external backing files. A usable image contains a bootable system compatible with the Nestlet guest agent.

#### Scenario: Import and use a disk
- **WHEN** a caller imports a valid system disk into an embedded client and starts a system machine from it
- **THEN** the machine supports existing restart, snapshot and fork semantics for the lifetime of that client
- **AND** closing the client releases its imported generation, machines and snapshots

#### Scenario: Source remains independent
- **WHEN** an import succeeds
- **THEN** the source file is unchanged and later changes to it do not alter the imported generation

#### Scenario: Invalid, duplicate or interrupted import
- **WHEN** the file is invalid, requires an external backing file, the ID already exists, volatile capacity is exhausted or the import is cancelled
- **THEN** the operation fails without publishing a partial generation or modifying the source

#### Scenario: Explicit external host
- **WHEN** a client explicitly connected to an external host requests local system-disk import
- **THEN** it rejects the operation without modifying that host or starting an embedded runtime

### Requirement: Ephemeral state by default
Embedded execution SHALL keep runtime metadata, image preparation, disks, snapshots and scratch data in volatile storage with no named runtime files or persistent store remaining. It SHALL NOT fall back to disk-backed temporary storage or a persistent cache. This is not a secure-erasure guarantee: OS swap, core dumps, system logs, SDK installation artifacts and user-selected destinations are outside its scope.

#### Scenario: No persistent runtime state
- **WHEN** an application runs and closes an embedded machine using its defaults
- **THEN** no Nestlet runtime store, image cache, disk, snapshot, socket or temporary runtime file remains on the host
- **AND** no preexisting Nestlet store or external host is modified

#### Scenario: Insufficient volatile storage
- **WHEN** volatile backing cannot be allocated or reaches its limit during preparation or execution
- **THEN** the operation reports the failure and cleans up its owned partial resources without using persistent storage as a fallback

#### Scenario: Explicit user data
- **WHEN** a caller explicitly mounts or exports data to a user-selected destination
- **THEN** the operation uses that destination and closing the runtime does not delete the user's data

### Requirement: Owned resources and abnormal termination
An embedded runtime SHALL track its machines, processes and volatile artifacts. Normal close SHALL release owned resources or report unconfirmed cleanup. Abrupt application termination SHALL leave no owned QEMU or helper processes or named runtime files, without a persistent watchdog or external daemon. Runtime instances SHALL NOT clean up each other's or an external host's resources.

#### Scenario: Normal and exceptional disposal
- **WHEN** a client or machine is closed normally or its application scope exits with an exception
- **THEN** all resources it owns are stopped and released, or an actionable cleanup failure is returned

#### Scenario: Process killed during execution
- **WHEN** the application is killed while a machine or helper is running or starting
- **THEN** no owned QEMU or helper remains and no named runtime file is left behind

#### Scenario: Independent applications
- **WHEN** two applications use embedded runtimes concurrently and one closes
- **THEN** the other application's machines and any separately running system daemon remain unaffected

### Requirement: Shared versioned native contract
Embedded SDKs SHALL invoke shared Rust application behavior through a narrow versioned C ABI. The TypeScript Node-API and Go/cgo adapters SHALL use that contract without duplicating runtime rules. The ABI SHALL define version compatibility, handle and buffer ownership, asynchronous completion, cancellation, stream backpressure, errors and shutdown. An incompatible binding or native library SHALL fail before executing an operation.
 
#### Scenario: An incompatible native binding
- **WHEN** an SDK loads a native library with an incompatible ABI version
- **THEN** initialization fails with an actionable error before starting a VM or contacting a daemon
 
#### Scenario: Shared behavior across transports
- **WHEN** embedded and explicitly selected external-host SDKs perform the same supported operation
- **THEN** shared application validation, results and error reasons follow the same contract while external authorization checks remain enforced

### Requirement: Safe language bindings
The Node-API and C/Go bindings SHALL preserve native resource ownership across asynchronous calls, cancellation and repeated close; SHALL NOT unwind a Rust panic through a foreign ABI; SHALL NOT retain invalid foreign memory or invoke callbacks after disposal; and SHALL keep Node's event loop responsive while VM operations wait.

#### Scenario: Concurrent cancellation and close
- **WHEN** an application cancels an in-flight operation and closes the runtime concurrently
- **THEN** it receives a deterministic outcome or explicit cleanup error without use-after-free, double release or late callback

### Requirement: Explicit platform prerequisites
Embedded mode SHALL initially target only Linux x86-64 with usable `/dev/kvm`. Unsupported platforms, unavailable KVM, absent or invalid native artifacts and mismatched versions SHALL fail with a typed actionable error and SHALL NOT fall back to a daemon or start a VM.

#### Scenario: KVM unavailable
- **WHEN** the application starts an embedded machine without access to `/dev/kvm`
- **THEN** the call fails naming the missing prerequisite without silently connecting to another host
