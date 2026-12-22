## MODIFIED Requirements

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
