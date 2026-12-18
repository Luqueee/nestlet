# host-workspace-api Specification

## Purpose

Let a local consumer start, observe and release service workspaces through a host API without owning the VM process or using the guest control protocol.

## Requirements

### Requirement: Private versioned host service
The host SHALL expose a versioned unary gRPC service on a private Unix socket, scoped to one local caller session. Start SHALL select a configured local OCI layout by ID, accept explicit argv and environment overrides, and publish at most one TCP endpoint on host loopback. The host SHALL NOT run image commands implicitly or accept a layout path from the RPC caller.

#### Scenario: Unknown layout
- **WHEN** a caller supplies an image ID that was not configured at host startup
- **THEN** the host rejects the request before allocating a workspace

### Requirement: Idempotent start after an uncertain reply
The host SHALL reserve the caller's workspace ID before acquisition. A repeated Start with the same ID and equivalent input SHALL return the existing status without reacquiring; different input SHALL return a conflict. An unstarted ID closed by Release SHALL never start in that host session.

#### Scenario: Lost start reply
- **WHEN** a caller loses a Start response and repeats the request with the same ID and input
- **THEN** there is at most one acquisition for that ID

#### Scenario: Release arrives first
- **WHEN** Release succeeds for an admissible unknown ID before a delayed Start for that ID arrives
- **THEN** the delayed Start is rejected without creating resources

### Requirement: Truthful observation of workspace state
Inspect SHALL report host lifecycle separately from application readiness. The host SHALL publish the endpoint only while the workload start is acknowledged and no failure or release is known. A confirmed exit SHALL preserve its code or signal; loss of observation SHALL NOT invent an exit status. Failure details SHALL NOT expose environment values or raw guest output.

#### Scenario: Workload acknowledged but not ready
- **WHEN** the guest acknowledges the command before the service starts listening
- **THEN** status reports the running workload and endpoint without claiming application readiness

#### Scenario: Observation is lost
- **WHEN** the control stream ends without a confirmed exit
- **THEN** status reports observation loss without an exit code or signal

### Requirement: Finite renewable ownership lease
The host SHALL assign each accepted start a finite lease covering preparation and execution. Inspect SHALL NOT renew it. Renew SHALL extend only a live lease. Expiry SHALL use a monotonic clock and trigger release even when the client disconnects. Renew after expiry or accepted release SHALL NOT resurrect the workspace.

#### Scenario: Client disappears during preparation
- **WHEN** the client stops renewing before preparation finishes
- **THEN** expiry prevents further startup and the host cleans up resources already acquired or acquired by in-flight work as it settles

### Requirement: Release confirms only completed cleanup
Release SHALL be idempotent and stop only work owned by the identified workspace, not its shared cache or input. It SHALL prevent further endpoint publication once accepted. The host SHALL report release complete only after confirming cleanup, preserve the original failure separately, and allow retry of incomplete cleanup.

#### Scenario: Release races with acquisition
- **WHEN** Release is accepted while a start step is in flight
- **THEN** the host prevents further startup, cleans up any resulting resources and does not report release complete until cleanup is confirmed

#### Scenario: Cleanup fails after workload failure
- **WHEN** a workload fails and stopping its owned resources fails as well
- **THEN** status retains both failures and a later Release retries cleanup without starting a workspace

### Requirement: Bound host admission and retention
The host SHALL bound request size, concurrent acquisitions and retained workspace IDs. Reserved IDs and release markers SHALL NOT be evicted to admit another operation during the same host session. Admission failure SHALL NOT prevent inspecting, releasing or renewing an existing workspace.

#### Scenario: Host admission capacity is exhausted
- **WHEN** a caller asks to start another workspace after reaching the configured limit
- **THEN** the host rejects the new start and still permits cleanup of already tracked resources

### Requirement: Local host inventory

The host SHALL return a bounded snapshot of its active workspace IDs, image IDs and states over its existing owner-only Unix socket. It SHALL omit released records and sensitive inputs.

#### Scenario: An idle host answers inventory
- **WHEN** an authorized client lists a reachable host with no active workspaces
- **THEN** the host returns an empty inventory successfully

### Requirement: Workspace command attachment

The host SHALL support foreground command execution with streaming output and optional input and terminal attachment, without requiring an HTTP forwarding port. Attachment SHALL be scoped to an owned workspace and SHALL propagate completion and cancellation without changing existing unary lease calls.

#### Scenario: Existing workspace service client
- **WHEN** a client invokes the existing Start, Inspect, Renew and Release RPCs for a forwarded HTTP workload
- **THEN** the host preserves the existing request and lifecycle behavior

#### Scenario: Attachment connection is lost
- **WHEN** a foreground client disconnects before guest completion is confirmed
- **THEN** the host initiates cleanup under its lease contract and does not report a fabricated exit code

### Requirement: Explicit network mode for foreground attachment

The host SHALL accept an additive network opt-in on Attach and acknowledge it only after successful network-enabled workspace startup. It SHALL use the existing guest-networking capability without adding forwarding listeners. Attach requests omitting the opt-in SHALL remain disconnected. Network setup failure SHALL be reported and shall trigger owned cleanup.

#### Scenario: An existing attachment caller omits the option
- **WHEN** an existing client sends a valid Attach start without the network opt-in
- **THEN** the host starts a disconnected workspace without changing existing wire behavior

#### Scenario: An attached workspace requests a network
- **WHEN** an authorized client opts in and guest network setup succeeds
- **THEN** the workspace uses user-mode networking and the host acknowledges the mode without publishing any TCP endpoint

#### Scenario: Network setup is unavailable
- **WHEN** the opted-in guest cannot complete required network initialization
- **THEN** the host reports startup failure and attempts cleanup without claiming network readiness

### Requirement: Host-controlled system statistics for foreground sessions

A shared local host SHALL allow its operator to opt in to an isolated guest system-statistics view for foreground attachments. This setting SHALL default off, SHALL NOT be settable by guest argv or environment, and SHALL NOT affect unary workspaces or networking. If the setting is enabled and the guest cannot provide the requested view, the host SHALL report startup failure and release the owned workspace instead of silently falling back.

#### Scenario: Opted-in Debian installation
- **WHEN** a local operator enables the setting and attaches to a compatible guest
- **THEN** the foreground process receives the isolated guest system-statistics view

#### Scenario: Default or unary workspace
- **WHEN** the setting is omitted, or the workspace is not created by a foreground attachment
- **THEN** the current restricted process-only procfs remains in effect

#### Scenario: Incompatible guest
- **WHEN** the operator enables the view and the guest cannot provide it
- **THEN** the foreground command does not start and the host attempts cleanup

### Requirement: Negotiated local resource service
The host SHALL expose machine and durable resource operations in a separate versioned service on the private socket. It SHALL negotiate backend and guest features before use, authorize opaque handles in the owning scope, enforce admission and byte limits, and accept data streams rather than caller host paths. Existing v1 acquisition, release and configured image selection SHALL remain unchanged.

#### Scenario: Older host
- **WHEN** the SDK requests machine creation from a v1-only host
- **THEN** it reports an unsupported service without attempting a v1 start or altering v1 clients' ability to acquire workspaces

#### Scenario: Foreign resource
- **WHEN** a plan references another owner's volume or snapshot
- **THEN** the host rejects it before starting a VM and discloses no resource contents

### Requirement: Scoped resource resolution
The host SHALL resolve references only within the authorized owner, host and expected resource kind. It SHALL pin the resolved generation for an operation and its replay, reject stale handles and missing or ambiguous references, and reserve explicit machine names atomically. It SHALL NOT retry a failed lookup as a different kind, path or registry pull.

#### Scenario: Reused name
- **WHEN** a machine has been destroyed and another machine takes its name
- **THEN** the old handle fails and replaying an earlier fork request cannot select the replacement

#### Scenario: Conflicting names
- **WHEN** two independent forks request the same child name concurrently
- **THEN** at most one obtains the name and a conflict does not modify the winner or the source

#### Scenario: Ambiguous source
- **WHEN** a source string identifies different machines by ID and by name, or matches only an image tag
- **THEN** fork rejects the reference without creating a child

### Requirement: Recoverable machine operations
Mutations SHALL use scoped request IDs with bounded replay retention and serialize conflicting changes per resource. Replays within retention SHALL return the recorded outcome for identical input and reject changed input. An uncertain reply SHALL NOT cause automatic recreation after retention. Lease expiry SHALL reclaim running and stopped machine resources, not independently published artifacts. Unconfirmed cleanup SHALL remain observable and prevent unsafe reuse.

#### Scenario: Lost creation reply
- **WHEN** start succeeds but its reply is lost and the same request is retried within retention
- **THEN** the host returns the original machine identity and ownership without a second allocation

#### Scenario: Abandoned stopped machine
- **WHEN** the owner stops renewing after stop
- **THEN** expiry releases the retained writable disk and reports any incomplete cleanup without removing published images, volumes or checkpoints
