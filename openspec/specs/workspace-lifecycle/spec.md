# workspace-lifecycle Specification

## Purpose

Define when an owned VM-backed workspace is available and how its process and resources are terminated without claiming that guest applications or security isolation have been verified.

## Requirements

### Requirement: Owned instance preparation
The runtime SHALL create unique private per-instance writable resources and associate them with the instance that owns them. Concurrent instances SHALL NOT reuse each other's writable disks, control channels or temporary directories. Caller-provided base images SHALL NOT be modified or removed by instance cleanup.

#### Scenario: Concurrent instances
- **WHEN** two instances start using the same read-only base image
- **THEN** each uses independent writable resources and stopping one does not remove or stop the other

#### Scenario: Partial preparation failure
- **WHEN** preparation fails after some instance resources were created
- **THEN** the runtime attempts cleanup only for those owned resources and reports any cleanup failure along with the original error

### Requirement: Cleanup directory identity
Instance directories require exclusive use: external processes MUST NOT rename, replace or mutate them during the lifecycle. Before each cleanup attempt the runtime SHALL check that the path identifies the original instance directory and SHALL report incomplete cleanup without removing a replacement detected by that check. The check and removal are not atomic and do not protect against concurrent external modifications after the check.

#### Scenario: Directory replaced before cleanup
- **WHEN** the instance directory has been replaced before cleanup starts
- **THEN** cleanup reports that ownership could not be confirmed and does not remove the replacement

### Requirement: Guest-confirmed availability
A successful start SHALL require a readiness message from the guest on the instance's control channel before a bounded deadline. Starting a host process or connecting its transport alone SHALL NOT count as readiness. The readiness result SHALL mean only that the guest readiness service has reached its defined ready point, not that an application, OCI image or container is ready.

#### Scenario: Guest becomes ready
- **WHEN** the owned guest sends the expected readiness message before the deadline and its VM process is alive
- **THEN** start returns a usable lifecycle handle for that instance

#### Scenario: Channel connected but guest not ready
- **WHEN** the transport connects but no valid readiness message arrives before the deadline
- **THEN** start fails with a readiness timeout and attempts cleanup

#### Scenario: Process exits before readiness
- **WHEN** the owned VM process exits before the guest is ready
- **THEN** start fails with the exit context and attempts cleanup rather than returning a handle

#### Scenario: Invalid readiness message
- **WHEN** the guest sends a malformed or unexpected readiness message before readiness
- **THEN** start fails with a protocol error and attempts cleanup

### Requirement: Bounded termination and truthful cleanup
Stopping a running instance SHALL terminate and reap its owned VM process and remove its owned temporary resources before reporting successful cleanup. Termination and cleanup SHALL be bounded; if termination cannot be confirmed, the runtime SHALL report an error and SHALL NOT claim resources were cleaned. It SHALL preserve the primary failure and identify any additional cleanup failure. Repeated stop after confirmed cleanup SHALL succeed without affecting other processes or files.

#### Scenario: Stop a ready instance
- **WHEN** stop is requested for a ready instance and termination and cleanup complete
- **THEN** stop returns success only after the VM has exited and its owned temporary resources are gone

#### Scenario: Cleanup fails
- **WHEN** process termination cannot be confirmed or an owned resource cannot be removed
- **THEN** stop reports which stage failed and does not report full cleanup as successful

#### Scenario: Stop twice
- **WHEN** stop is called again after a confirmed successful stop
- **THEN** it succeeds without attempting to terminate unrelated processes or remove unrelated resources

### Requirement: Failure and scope are observable
The runtime SHALL distinguish preparation, launch, readiness, premature process exit and cleanup failures with actionable context. Its documentation SHALL state the exercised host configuration, guest fixture and known limitations; passing tests SHALL NOT claim untested platform compatibility, crash recovery or a security boundary.

#### Scenario: QEMU is unavailable
- **WHEN** the required QEMU executable cannot be started
- **THEN** start reports the launch failure and the outcome of cleanup

#### Scenario: Another backend is unavailable
- **WHEN** the executable the selected non-QEMU backend requires cannot be started
- **THEN** start reports the launch failure, names the backend, and reports the outcome of cleanup

#### Scenario: Unverified platform
- **WHEN** the lifecycle has only been exercised on one host configuration
- **THEN** the documented evidence identifies that configuration and does not imply other platforms have passed

### Requirement: Boot console reports only problems
A Linux guest that the host boots directly from a kernel SHALL be started so that the kernel writes errors and panics, but not informational messages, to its boot console. The guest SHALL still be able to read all kernel messages from the kernel log.

#### Scenario: Kernel panic during boot
- **WHEN** the kernel panics before the guest is ready on a machine whose console the host reads
- **THEN** the panic message reaches the boot console

#### Scenario: Normal boot
- **WHEN** a guest becomes ready without kernel errors
- **THEN** its boot console has no informational kernel messages and `dmesg` in the guest shows them

#### Scenario: Guest network setup fails
- **WHEN** the init of Nestlet's guest assets cannot configure the requested network
- **THEN** the host still receives that failure through the boot console
