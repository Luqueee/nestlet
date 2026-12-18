## ADDED Requirements

### Requirement: Host stops cleanly
The host SHALL treat SIGTERM, SIGINT and SIGHUP as a request to stop, in the foreground and under socket activation: it SHALL stop accepting connections and machine starts, destroy its machines within a bound, and exit 0 only when none of their processes is left. The service unit written by `nestlet setup` SHALL signal the host alone first (`KillMode=mixed`) and allow it a stop timeout longer than that bound before systemd kills the remaining processes.

#### Scenario: Stop with machines running
- **WHEN** the host receives SIGTERM while machines run
- **THEN** every machine is destroyed, no QEMU process of the host remains and the host exits 0

#### Scenario: Stop during a start
- **WHEN** the host receives SIGTERM while a machine is starting
- **THEN** the start fails, no QEMU process of the host remains and the host exits 0

#### Scenario: Stop that does not finish
- **WHEN** a machine is not destroyed within the bound or a second signal arrives
- **THEN** the host kills what is left, says so on its log and exits nonzero

#### Scenario: Units stop the host cleanly
- **WHEN** `nestlet setup` writes the service unit, including on a rerun over an older unit
- **THEN** the unit has `KillMode=mixed` and a `TimeoutStopSec` above the host's shutdown bound
