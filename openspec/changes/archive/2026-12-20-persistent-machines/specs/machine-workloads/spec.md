## MODIFIED Requirements

### Requirement: Detached ownership
A machine created with detached ownership SHALL live until it is deleted or until its host stops without being able to keep it, with no owner stream, grace period or lease.

#### Scenario: Detached machine outlives its creator
- **WHEN** a client creates a detached machine and then closes its connection or exits
- **THEN** the machine keeps running, other clients can list it, run processes in it, stop, restart and delete it, and the host never reclaims it on a timer

#### Scenario: Detached machine refuses owner and lease calls
- **WHEN** a caller opens an owner stream for a detached machine or renews its lease
- **THEN** the host refuses with FAILED_PRECONDITION and the machine's lifetime does not change

#### Scenario: Detached machine and host shutdown
- **WHEN** the host stops while a detached machine that cannot be kept is running
- **THEN** the machine is ended as any other machine of that host and is not listed by the next host session

## ADDED Requirements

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
