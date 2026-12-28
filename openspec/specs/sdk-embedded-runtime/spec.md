# sdk-embedded-runtime Specification

## Purpose

Define the runtime that the SDKs run inside the application process: its artifacts, lifetime, ephemeral state and native interface.

## Requirements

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

### Requirement: Import a system disk into an embedded runtime
Embedded clients SHALL import a caller-selected QCOW2 file, ID and role through a read-only descriptor and return a system-disk reference owned by that runtime. The runtime SHALL validate a temporary copy before publication without modifying the source or accepting external backing files. A usable image contains a bootable system compatible with the Nestlet guest agent.

#### Scenario: Import and use a disk
- **WHEN** a caller imports a valid system disk into an embedded client and starts a system machine from it
- **THEN** the machine supports existing restart, snapshot and fork semantics for the lifetime of that client
- **AND** closing the client releases its imported generation, machines and memory snapshots, while its disk snapshots remain usable without that generation

#### Scenario: Source remains independent
- **WHEN** an import succeeds
- **THEN** the source file is unchanged and later changes to it do not alter the imported generation

#### Scenario: Invalid, duplicate or interrupted import
- **WHEN** the file is invalid, requires an external backing file, the ID already exists, temporary capacity is exhausted or the import is cancelled
- **THEN** the operation fails without publishing a partial generation or modifying the source

#### Scenario: Explicit external host
- **WHEN** a client explicitly connected to an external host requests local system-disk import
- **THEN** it rejects the operation without modifying that host or starting an embedded runtime

### Requirement: Ephemeral state by default
Embedded execution SHALL keep machine disks, forks, imported disks and memory snapshots only for the lifetime of their runtime, in a private directory of that runtime inside the SDK data directory. Only images and disk snapshots SHALL remain, in the SDK data directory. This is not a secure-erasure guarantee: freed disk blocks, OS swap, core dumps, system logs, SDK artifacts and user-selected destinations are outside its scope.

#### Scenario: No persistent runtime state
- **WHEN** an application runs and closes an embedded machine using its defaults
- **THEN** no machine disk, memory snapshot, socket or temporary runtime file remains, and only image data and disk snapshots remain in the SDK data directory
- **AND** no installed host's store is modified

#### Scenario: Insufficient volatile storage
- **WHEN** the data directory cannot be created or written, or its file system fills up during preparation or execution
- **THEN** the operation reports the cause and the location, cleans up its owned partial resources and does not use another location

#### Scenario: Explicit user data
- **WHEN** a caller explicitly mounts or exports data to a user-selected destination
- **THEN** the operation uses that destination and closing the runtime does not delete the user's data

#### Scenario: Guest write finds no space
- **WHEN** a guest write fails because the file system of the data directory is full
- **THEN** the guest receives an I/O error and the machine is not paused, so the caller's command ends instead of waiting

### Requirement: Owned resources and abnormal termination
An embedded runtime SHALL track its machines, processes and temporary artifacts. Normal close SHALL release owned resources or report unconfirmed cleanup. Abrupt application termination SHALL leave no owned QEMU or helper processes, and no named runtime file outside the SDK data directory, without a persistent watchdog or external daemon. Runtime instances SHALL NOT clean up resources in use by each other or by an external host.

#### Scenario: Normal and exceptional disposal
- **WHEN** a client or machine is closed normally or its application scope exits with an exception
- **THEN** all resources it owns are stopped and released, or an actionable cleanup failure is returned

#### Scenario: Process killed during execution
- **WHEN** the application is killed while a machine or helper is running or starting
- **THEN** no owned QEMU or helper remains, and the next runtime that opens the data directory removes its machine disks

#### Scenario: Process killed while writing the data directory
- **WHEN** the application is killed while it stores an image or a disk snapshot
- **THEN** the partial result is never visible, existing data stays valid and a later runtime removes the leftovers

#### Scenario: Independent applications
- **WHEN** two applications use embedded runtimes concurrently and one closes
- **THEN** the other application's machines and any separately running system daemon remain unaffected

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

### Requirement: Explicit platform prerequisites
Embedded mode SHALL initially target only Linux x86-64 with usable `/dev/kvm`. Unsupported platforms, unavailable KVM, absent or invalid native artifacts and mismatched versions SHALL fail with a typed actionable error and SHALL NOT fall back to a daemon or start a VM.

#### Scenario: KVM unavailable
- **WHEN** the application starts an embedded machine without access to `/dev/kvm`
- **THEN** the call fails naming the missing prerequisite without silently connecting to another host

### Requirement: SDK data directory
Embedded runtimes SHALL store images and disk snapshots in `$XDG_STATE_HOME/nestlet/sdk`, with the usual `$HOME` fallback, unless the caller selects a directory. The directory SHALL be private to its owner and shared safely by concurrent runtimes. Selecting one together with an external host SHALL be rejected.

#### Scenario: Image reused by a later run
- **WHEN** an application starts a machine from an image that an earlier run pulled into the same directory
- **THEN** the machine starts without contacting the registry or preparing the image again

#### Scenario: Concurrent programs
- **WHEN** two programs pull and start the same missing image against one directory
- **THEN** both machines start from verified content and neither program corrupts or removes data the other uses

#### Scenario: Selected directory
- **WHEN** a caller selects a data directory
- **THEN** the runtime uses only that directory, and images and snapshots of the default one are not visible

#### Scenario: Unsafe or incompatible directory
- **WHEN** the directory belongs to another user, is accessible to others, is on a recognized network filesystem or was written by a newer SDK
- **THEN** the first operation fails naming the directory and the cause, and leaves it unchanged

#### Scenario: External host
- **WHEN** a client selects both an external host and a data directory or cache limit
- **THEN** the client rejects the configuration without contacting the host

### Requirement: Image cache limit
Embedded runtimes SHALL evict pulled images, least recently used first, while image data exceeds a configurable limit that defaults to 20 GiB. Eviction SHALL NOT remove an image in use by any process, machine or disk snapshot, an image that was built, committed or loaded, or any disk snapshot.

#### Scenario: Limit exceeded
- **WHEN** a pull leaves image data above the limit
- **THEN** unused pulled images are removed by oldest use until it fits or none remains eligible

#### Scenario: Image larger than the limit
- **WHEN** a caller starts a machine from an image larger than the limit
- **THEN** the machine starts and the image becomes eligible for eviction once unused

#### Scenario: Snapshot keeps its base
- **WHEN** the image behind a disk snapshot would be evicted
- **THEN** the data that the snapshot needs is kept and the snapshot still starts

### Requirement: Default operations keep their runtime while they hold resources
The TypeScript operations that need no client SHALL keep their embedded runtime open while it holds a machine, a memory snapshot or a volume registration that they created, and SHALL close it once it holds none. Images and disk snapshots SHALL NOT keep it open. A volume registration alone SHALL NOT keep the application from exiting.

#### Scenario: Use a volume in later operations
- **WHEN** an application creates a volume, then opens it by name, mounts it in a machine, writes to it from the guest and removes it after destroying the machine
- **THEN** every operation succeeds and the written file is visible in the volume directory while the volume is registered

#### Scenario: Duplicate name
- **WHEN** an application creates a volume with the name of one it still has registered
- **THEN** the operation fails with already-exists and the existing registration is unchanged

#### Scenario: Volume outlives its machine
- **WHEN** the only machine that mounted a volume is destroyed
- **THEN** the volume can still be opened and mounted in another machine

#### Scenario: Refused removal
- **WHEN** removing a volume fails because a machine has it mounted
- **THEN** the registration and its data remain and the runtime stays open

#### Scenario: Last resource released
- **WHEN** an application removes its last volume and holds no machine or memory snapshot
- **THEN** the runtime closes, deleting a directory that it created for a volume
- **AND** a directory supplied by the application remains with its contents

#### Scenario: Exit with a registered volume
- **WHEN** an application ends without removing a volume
- **THEN** the process exits on its own, and a later run sees neither the registration nor the data of a directory the runtime created
- **AND** a directory supplied by the application remains with its contents
