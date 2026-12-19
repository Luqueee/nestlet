## MODIFIED Requirements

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

