# machine-workloads Specification

## Purpose

Provide one machine API for VM lifecycle and interactive or service workloads, with host-owned behavior shared across language SDKs.

## Requirements

### Requirement: Explicit workload execution
The machine service SHALL support starting a workload on a machine with explicit arguments, environment, working directory and user, subject to host validation. Image preparation and machine boot SHALL NOT implicitly run image entrypoints or commands.

#### Scenario: Explicit command
- **WHEN** a caller starts a workload with an argument vector and environment on an owned running machine
- **THEN** the host starts that workload with those values and reports its identity or a structured error

#### Scenario: Boot without a workload
- **WHEN** a caller starts a machine without requesting a workload
- **THEN** neither the image entrypoint nor its default command runs automatically

### Requirement: Host-owned primary workload
The host SHALL support one explicit, host-owned primary image workload per machine, independent of start and interactive RPCs. It SHALL resolve image defaults and valid overrides, report state and confirmed exit, and support workspace-equivalent cleanup on exit. Failures SHALL distinguish execution from unconfirmed cleanup; terminal observations SHALL be bounded and session-local.

#### Scenario: Image default command
- **WHEN** a caller explicitly requests the image's default workload on an image machine
- **THEN** the host uses its configured entrypoint followed by its command, applies its execution defaults and valid overrides, and reports startup or a structured error

#### Scenario: Image working directory
- **WHEN** an image workload omits a working-directory override
- **THEN** the host uses the image's configured working directory, or `/` if it is absent or empty

#### Scenario: Missing or invalid image command
- **WHEN** the default workload is requested but the image has no valid nonempty command
- **THEN** the host rejects the request without guessing or starting a different command

#### Scenario: Start call disconnects
- **WHEN** a start request has been accepted and its caller disconnects
- **THEN** the host continues to own and observe the workload until it exits or its machine is released, and another authorized caller can observe its state

#### Scenario: Concurrent or replayed start
- **WHEN** equivalent start requests are replayed or race for the same machine
- **THEN** the host does not start duplicate primary workloads and returns a consistent outcome or a structured conflict

#### Scenario: Workload exits
- **WHEN** the primary workload exits with a code or signal
- **THEN** the host records the confirmed result, performs any requested workspace-equivalent machine cleanup, and reports unconfirmed cleanup separately from the workload result

### Requirement: Interactive process streams
The machine service SHALL support bounded streaming of stdin, stdout, stderr and exit status, optional PTY allocation and resize, cancellation and backpressure. It SHALL report setup and runtime errors without claiming a successful exit. A process start SHALL be able to ask for the image's default command, resolved by the host as for the primary workload.

#### Scenario: Interactive terminal
- **WHEN** a caller starts a PTY workload, sends input and resizes its terminal
- **THEN** the workload receives input and resize events and the caller receives its output and exit status

#### Scenario: Disconnect during execution
- **WHEN** an interactive execution stream is cancelled or the client disconnects
- **THEN** the host stops that stream's associated process and reports or retains any cleanup failure rather than claiming successful cleanup

#### Scenario: Image default process
- **WHEN** a caller starts a process on a running image machine with the image default and no argument vector
- **THEN** the host runs the image's configured entrypoint followed by its command, and the caller receives its output and exit status

#### Scenario: Image default refused
- **WHEN** a process start has both an argument vector and the image default, asks for it on a system-disk machine, or asks for it on an image without a valid nonempty command
- **THEN** the host runs nothing and refuses with `INVALID_ARGUMENT`, `FAILED_PRECONDITION` with `UNSUPPORTED_FOR_IMAGE_MACHINES`, or `FAILED_PRECONDITION` respectively

### Requirement: Explicit loopback forwarding
The host SHALL support explicitly requested guest TCP forwarding to a host loopback endpoint for eligible machines, without exposing the endpoint on a non-loopback interface by default. A returned endpoint SHALL NOT imply application readiness.

#### Scenario: Forward a service
- **WHEN** an authorized caller requests a valid guest TCP port and forwarding is available
- **THEN** the host returns an allocated loopback endpoint and removes the forwarding resource on machine teardown

#### Scenario: Invalid or unsupported forward
- **WHEN** the requested port is invalid or the machine backend cannot forward it
- **THEN** the host returns a structured error and does not report an endpoint

#### Scenario: Network omitted
- **WHEN** a caller starts a machine without requesting network access
- **THEN** the machine is offline and the host does not create a forward

### Requirement: Host owns lifecycle and recovery
The host SHALL enforce ownership, lifetime, timeouts and cleanup for machines, workloads and forwarding resources independent of SDK timers. A client SHALL be able to observe machine and workload state and cleanup failures. Stream ownership loss SHALL lead to resource reclamation after the configured grace period unless a valid owner has taken over. Renewable-lease ownership SHALL instead end on release or host-enforced expiry.

#### Scenario: Existing owner mode
- **WHEN** an existing client creates a machine without specifying an ownership mode
- **THEN** the host retains the existing owner-stream and grace-period behavior

#### Scenario: Lease begins when running
- **WHEN** a renewable-lease machine completes boot and enters the running state
- **THEN** the host starts its configured lease TTL and reports the remaining time

#### Scenario: Renew a lease from another client
- **WHEN** a machine has a renewable lease and another authorized client renews it before expiry
- **THEN** the host extends its deadline and the machine and primary workload remain available independently of the start RPC

#### Scenario: Lease expires or is released
- **WHEN** a lease expires or an authorized caller releases its machine
- **THEN** the host ends its workloads and reclaims the machine and forwarding resources, or reports unconfirmed cleanup without claiming successful release

#### Scenario: Renewal after expiry
- **WHEN** a client renews an expired or released lease
- **THEN** the host rejects renewal and does not revive the machine or its workload

#### Scenario: Ownership modes do not mix
- **WHEN** a machine is created in one ownership mode
- **THEN** activity in the other mode cannot silently change its lifetime

#### Scenario: Managed host exits
- **WHEN** the application owning a per-application managed host exits
- **THEN** a renewable lease does not keep that host or its machines alive beyond the managed-host lifecycle

#### Scenario: Owner disappears
- **WHEN** a client owning a machine dies or loses its ownership connection and no owner replaces it within the configured grace period
- **THEN** the host reclaims the machine and its processes and forwarding resources

#### Scenario: Cleanup fails
- **WHEN** a process, forwarding resource or machine cannot be cleaned up
- **THEN** the host reports or retains the failure and does not confirm successful cleanup

#### Scenario: Host is told to stop
- **WHEN** the host receives SIGTERM, SIGINT or SIGHUP while machines run or start
- **THEN** it refuses new machine starts, reclaims every machine and its processes as for a release (a start in progress is cut short), and exits with status 0 only once no VM of it is left

#### Scenario: Shutdown cannot confirm cleanup
- **WHEN** a VM cannot be confirmed gone within the shutdown bound, or a second signal arrives
- **THEN** the host kills its remaining processes, reports what it could not confirm and exits nonzero

#### Scenario: Host killed
- **WHEN** the host process ends without running its shutdown (SIGKILL, a crash, the kernel's OOM killer)
- **THEN** the kernel ends the VMs it started, and the next host on the same cache and store ends any that remain and removes the dead host's instance directories, never signalling a process by pid alone

### Requirement: Machine discovery and retained results
The host SHALL provide paginated machine discovery and machine status, including primary workload and cleanup outcomes, under its machine access policy. Terminal observations SHALL be bounded and SHALL NOT be represented as durable across host restarts. Listings and diagnostics SHALL NOT disclose environment values or workload output.

#### Scenario: Discover and inspect
- **WHEN** an authorized caller lists machines and inspects a listed machine
- **THEN** the host returns its identity and current machine, workload and cleanup state, including any confirmed exit code or signal

#### Scenario: Host session ends
- **WHEN** the host session ends or a bounded terminal record is no longer retained
- **THEN** the host does not claim the old record is durable or that an unknown cleanup succeeded

### Requirement: Language-neutral generated clients
The canonical machine contract SHALL use language-neutral Protobuf and gRPC. Go and TypeScript SDKs SHALL derive protocol types and service clients from this contract using standard language tooling. The same contract SHALL be usable with standard generators for other languages without a language-specific Nestlet generator.

#### Scenario: Generating another language
- **WHEN** a developer uses a standard Protobuf/gRPC generator for another language
- **THEN** the canonical contract can produce its protocol types and service bindings without adding a language-specific Nestlet generator; this does not by itself declare that SDK supported

### Requirement: Direct local machine experience

The SDK SHALL offer a direct machine-oriented local entry point without requiring application code to supply a socket path, host configuration or asset paths, and without managing a workspace lease. It SHALL use the canonical machine protocol, connect to the shared local host when one answers on the standard socket and otherwise launch a private host with the same defaults, while keeping machine lifecycle and policy in the Rust host. An explicitly configured existing host MAY remain available.

#### Scenario: Start and dispose a local machine

- **WHEN** an application starts a machine using the language's direct local API with no arguments
- **THEN** it receives a machine handle without providing a socket or acquiring a workspace lease, and disposal releases its owned machine and associated resources

#### Scenario: Local runtime is unavailable

- **WHEN** the local runtime, installed assets or `/dev/kvm` are unavailable
- **THEN** the SDK reports an actionable failure naming `nestlet daemon install` and does not download artifacts, report a machine as started or connect to a host other than the standard socket or an explicit one

#### Scenario: Managed host ownership

- **WHEN** a managed local host or its owning application exits or fails during startup
- **THEN** cleanup and any uncertain outcome follow the reviewed ownership and recovery contract, without stopping an explicitly attached or shared host

#### Scenario: Concurrent local starts

- **WHEN** an application starts multiple machines concurrently through its local SDK
- **THEN** it shares one initialized host (shared or private) and no completed operation or machine is interrupted by another handle's disposal

#### Scenario: Applications use the same persistent store

- **WHEN** two applications start separate managed hosts using the same persistent store
- **THEN** both hosts can run concurrently without deleting or modifying the other's active staging or runtime files

#### Scenario: Conflicting persistent operations

- **WHEN** different hosts perform conflicting operations on the same image, disk or volume
- **THEN** the host serializes or rejects the conflict without corrupting data or removing resources in use

#### Scenario: Owning application disappears

- **WHEN** the application owning a managed host exits unexpectedly
- **THEN** the host detects loss of the owning application and attempts to reclaim its machines before exiting; cleanup is not represented as confirmed without evidence

#### Scenario: Managed host server dies

- **WHEN** the host server dies while its supervisor is alive
- **THEN** the supervisor terminates its managed process group without signaling unrelated processes and reports uncertain cleanup if termination cannot be confirmed

#### Scenario: Supervisor dies forcibly

- **WHEN** a managed supervisor dies forcibly while its process group may still contain guests
- **THEN** a later host does not sweep that session while its processes may remain alive and does not signal a process solely by a recorded PID or process-group number

### Requirement: Host-owned SDK behavior
The Rust host SHALL own validation, defaults, authorization, lifecycle and error semantics. SDKs SHALL keep only the transport and language-specific resource management needed to use the host; they SHALL NOT duplicate its behavioral policy. Common conformance scenarios SHALL verify equivalent observable outcomes and structured errors.

#### Scenario: Equivalent workload
- **WHEN** the same workload runs through the Go and TypeScript clients against the same host capabilities
- **THEN** both observe equivalent results and structured errors

#### Scenario: Unsupported capability
- **WHEN** a client requests a workload feature unavailable on the host
- **THEN** it receives the host's structured error without silently falling back to workspaces

#### Scenario: Machine resource defaults
- **WHEN** a machine creation request omits CPUs or memory
- **THEN** the host applies 1 CPU or 512 MiB respectively, while preserving any explicitly supplied nonzero resource

#### Scenario: Explicit zero machine resources
- **WHEN** a machine creation request explicitly supplies zero CPUs or zero memory using a presence-aware generated client
- **THEN** the host rejects it with a structured invalid-argument error before creating resources

#### Scenario: Legacy scalar resource fields
- **WHEN** an older generated client encodes a zero-valued non-optional CPU or memory scalar as absent
- **THEN** the host treats that field as omitted, since the wire representation does not retain the caller's intent

### Requirement: Safe migration from workspace API
The workspace service and the TypeScript lease API SHALL be removed only after equivalent real-host behavior has been verified, in-repository callers have migrated, external compatibility has been assessed, and an actual human has approved a documented removal and rollback decision; until then they SHALL remain available. A validation result or agent action SHALL NOT count as approval.

#### Scenario: Compatibility remains unknown
- **WHEN** external workspace callers cannot be ruled out or removal has not received human approval
- **THEN** the host continues to serve the workspace API and existing clients retain their behavior

#### Scenario: Parity before retirement
- **WHEN** removal is proposed
- **THEN** evidence covers workload startup and retained exit, real OCI inputs and defaults, discovery, forwarding, interactive streams, network behavior, both ownership modes, errors and cleanup on a real host, and documents migration and rollback for known consumers

#### Scenario: Approved removal
- **WHEN** the owner has approved the removal and its rollback plan and external compatibility has been assessed
- **THEN** the host no longer serves the workspace service, the TypeScript lease API is removed, and rollback is reinstalling the previous host binary and `nestlet@0.2.0`

### Requirement: One machine source
A machine creation request SHALL specify exactly one source: a catalog image reference or a system disk. A request with both, or with a removed configured-image field, SHALL be rejected before creating a machine.

#### Scenario: Conflicting machine sources
- **WHEN** a creation request specifies both a catalog image and a system disk
- **THEN** the host rejects the request before creating a machine

#### Scenario: Removed configured image field
- **WHEN** a request sets the reserved `configured_image_id` field
- **THEN** the host rejects it before creating a machine and names the catalog as the replacement

### Requirement: Detached ownership
A machine created or forked with detached ownership SHALL live until it is deleted or until its host stops without being able to keep it, with no owner stream, grace period or lease. A fork SHALL have the ownership its own request asks for, whatever the ownership of its source. A machine forked with `nestlet fork` SHALL be detached.

#### Scenario: Detached machine outlives its creator
- **WHEN** a client creates a detached machine and then closes its connection or exits
- **THEN** the machine keeps running, other clients can list it, run processes in it, stop, restart and delete it, and the host never reclaims it on a timer

#### Scenario: Fork from the command line
- **WHEN** a user runs `nestlet fork web --name copy` and the command ends
- **THEN** `copy` keeps running past the grace period of the host, until it is removed or the host stops

#### Scenario: Detached machine refuses owner and lease calls
- **WHEN** a caller opens an owner stream for a detached machine or renews its lease
- **THEN** the host refuses with FAILED_PRECONDITION and the machine's lifetime does not change

#### Scenario: Detached machine and host shutdown
- **WHEN** the host stops while a detached machine that cannot be kept is running
- **THEN** the machine is ended as any other machine of that host and is not listed by the next host session

### Requirement: Keepable machines survive a host stop
A detached machine booted from an image, with no volume, not created by a fork or snapshot restore, and offline or on the NAT network SHALL be kept when its host stops. Its guest SHALL be powered off gracefully and its disks and registry row retained, with no process of it left. The next host SHALL list it as `stopped` with the same ID, name, image reference and resources, and `RestartMachine` SHALL boot it again.

#### Scenario: Restart of the host
- **WHEN** a detached image machine has files written by a process in it and the host is stopped and started again
- **THEN** the machine is listed as `stopped` with its ID, name and image, restarts, and the files are there

#### Scenario: Machine that cannot be kept
- **WHEN** the host stops while a stream machine, a lease machine, a machine with a volume or a fork is running
- **THEN** each is destroyed and none is listed by the next host

#### Scenario: Guest that does not power off
- **WHEN** a detached machine's guest does not power off within the shutdown bound
- **THEN** the host kills it, destroys the machine and exits nonzero, keeping no doubtful disk

#### Scenario: Never started by itself
- **WHEN** a kept machine was running when its host stopped
- **THEN** the next host lists it as `stopped` and starts it only on a `RestartMachine`

#### Scenario: Host killed
- **WHEN** the host process ends without its shutdown while a detached machine runs and another was stopped
- **THEN** the next host removes the running one with the dead host's other leftovers and keeps the stopped one

#### Scenario: Damaged machine
- **WHEN** a kept machine's row is unreadable or its disk files are missing at host start
- **THEN** the host removes it, logs why and starts normally

### Requirement: Kept machines are self-contained
A kept machine SHALL NOT depend on the image cache or on the guest assets version it was created with: clearing the cache or removing an old guest version SHALL NOT stop it from starting.

#### Scenario: Cache cleared
- **WHEN** the image cache is deleted while the host is stopped
- **THEN** kept machines are still listed as `stopped` and start from their own disks

#### Scenario: Image removed
- **WHEN** a caller removes the image of a kept machine
- **THEN** the host removes it as for any image no running machine uses, and the machine still starts
