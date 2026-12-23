# python-sdk Specification

## Purpose

Let Python programs run Nestlet machines after a plain `pip install`, with an asynchronous, typed API that behaves like the other SDKs and feels native to Python.

## Requirements

### Requirement: Installation from PyPI
The Python SDK SHALL be installable as `nestlet` from PyPI on Python 3.11 or later, without a compiler or a Rust toolchain. On Linux x86-64 with glibc 2.28 or later the installation SHALL include the matching engine. On any other platform it SHALL install without an engine and remain usable with an external host.

#### Scenario: Supported platform
- **WHEN** a user installs `nestlet` on Linux x86-64 with glibc 2.28 or later and starts a machine with usable KVM
- **THEN** the machine starts without installing a daemon or downloading an engine

#### Scenario: Platform without an engine
- **WHEN** a user installs `nestlet` on macOS, Windows, Linux arm64 or a Linux with musl
- **THEN** the installation succeeds and a client connected to an external host works

#### Scenario: Embedded machine without an engine
- **WHEN** a program starts an embedded machine from an installation that has no engine
- **THEN** the call fails with a typed error naming the supported platform and the external-host option, and starts no process

#### Scenario: Beside other packages
- **WHEN** the application's environment already uses a supported release of protobuf 6 or 7
- **THEN** `nestlet` installs and imports without changing that major version

### Requirement: Asynchronous and typed API
Every operation that reaches a runtime or host SHALL be an `asyncio` coroutine, and importing the package or creating a client SHALL perform no I/O. The package SHALL ship complete type information for its public API. Durations SHALL be given in seconds, and memory in MiB or as a size with a unit.

#### Scenario: Unused client
- **WHEN** a program imports the package, creates a client and closes it without an operation
- **THEN** no runtime is opened, no file is created and no connection is made

#### Scenario: Event loop stays responsive
- **WHEN** a program starts a machine while another task runs on the same event loop
- **THEN** the other task keeps running while the runtime opens and the machine boots

#### Scenario: Type checking
- **WHEN** a program that uses the public API correctly is checked with a strict type checker
- **THEN** the package reports no missing or untyped definitions

#### Scenario: Size with a unit
- **WHEN** a caller asks for `"2GiB"` of memory
- **THEN** the request carries 2048 MiB, as in the other SDKs, and the host validates the result

### Requirement: Scoped ownership of machines
Starting, forking or restoring a machine SHALL work both with `await` and as an asynchronous context manager. Leaving the context SHALL destroy the machine and wait for its release, however the block ends. A machine started without a client SHALL own its runtime and close it with the machine.

#### Scenario: Normal exit
- **WHEN** the block of `async with Machine.start(...)` ends
- **THEN** the machine is destroyed, its runtime is closed and no process of either remains

#### Scenario: Exception in the block
- **WHEN** the block raises an exception
- **THEN** the machine is destroyed and the caller receives that exception

#### Scenario: Failed release
- **WHEN** the block raises and releasing the machine also fails
- **THEN** the caller receives both failures

#### Scenario: Shared client
- **WHEN** two machines are started from one client and one leaves its context
- **THEN** the other keeps running until its own context or the client ends

### Requirement: Cancellation and timeouts
Cancelling the task that awaits an operation SHALL cancel the operation in the runtime or host and raise the standard cancellation error. A cancelled start SHALL leave no machine owned by the client. Releases already under way SHALL complete.

#### Scenario: Cancelled start
- **WHEN** a task is cancelled while a machine is starting
- **THEN** the task ends with `CancelledError` and no machine or process of that start remains once the client closes

#### Scenario: Timeout around a wait
- **WHEN** `asyncio.timeout` expires while a program waits for a process
- **THEN** the wait ends with `TimeoutError` and the machine keeps running

#### Scenario: Cancelled inside a context
- **WHEN** a task is cancelled inside `async with Machine.start(...)`
- **THEN** the machine is destroyed before the cancellation leaves the block

### Requirement: Interactive processes
A machine SHALL run a process with separate asynchronous standard input, output and error, an optional terminal, and an exit result. Output that nobody reads SHALL be held only up to a bound, after which the guest process waits. Leaving the context of a process SHALL end it.

#### Scenario: Conversation with a process
- **WHEN** a program writes to the standard input of `cat` and closes it
- **THEN** it reads the same bytes from its standard output and an exit code of 0

#### Scenario: Unread output
- **WHEN** a process writes more output than the bound and the program does not read it
- **THEN** the memory of the program stays bounded and no output is lost once it reads

#### Scenario: Process context ends early
- **WHEN** the context of a running process ends
- **THEN** the process is terminated and its machine keeps running

### Requirement: Typed errors
Failures SHALL be raised as exceptions that share one base class. A failure reported by the runtime or host SHALL carry its operation, reason, kind and metadata, equal in embedded and external mode and to those of the other SDKs. An invalid argument that the SDK detects SHALL be raised before any request, naming the argument.

#### Scenario: Unknown volume
- **WHEN** a program opens a volume that does not exist
- **THEN** the exception carries the reason `not_found`, which the program can compare without reading the message

#### Scenario: Host diagnostics
- **WHEN** an operation fails with text from the host that is not meant for callers
- **THEN** the exception message does not include that text

#### Scenario: Malformed reference
- **WHEN** a program passes a volume where an image is expected
- **THEN** the call raises a configuration error naming the argument and sends nothing

### Requirement: Host selection
A client SHALL run the embedded engine unless the caller names a host socket by argument or in `NESTLET_SOCKET`. `NESTLET_DATA_DIR` and the data directory and cache limit arguments SHALL apply to the embedded engine only. Arguments SHALL take precedence over the variable of the same meaning. The SDK SHALL NOT look for a daemon or fall back to one.

#### Scenario: Default
- **WHEN** a program creates a client with no argument or variable while a system daemon is running
- **THEN** its machines run in the embedded engine and the daemon is not contacted

#### Scenario: External host
- **WHEN** a client names a host socket
- **THEN** its operations use that host and no embedded engine is opened

#### Scenario: Contradictory selection
- **WHEN** a client selects both a host socket and a data directory or cache limit
- **THEN** it raises a configuration error without contacting the host or opening an engine

### Requirement: Forked processes are refused
A client that has opened an embedded engine SHALL refuse operations from a process created by `fork`, instead of waiting for a runtime that does not exist there. The parent's machines SHALL be unaffected.

#### Scenario: Client used in a forked child
- **WHEN** a child created by `fork` uses a client that its parent opened
- **THEN** the call fails at once with an error that says to open a client in the child

#### Scenario: Child exits
- **WHEN** a forked child exits without using the client
- **THEN** the parent's machines keep running
