## ADDED Requirements

### Requirement: Complete output for a slow client
On a Linux guest, the time a foreground process has to end its output after it exits SHALL NOT run while the client holds back output, until the agent has read a documented amount after the exit. That amount SHALL cover what the process can leave in output pipes of the default size. Past it the wait SHALL be bounded as for any other process, and SHALL end when the client disconnects or the process is stopped.

#### Scenario: Client that pauses
- **WHEN** a command with output pipes of the default size exits while its client is not reading, leaves no other process writing to its output, and the client reads again later than the documented bound
- **THEN** the client receives the complete output of the command and its exit status

#### Scenario: Endless writer in the background
- **WHEN** a command exits and leaves a process that writes to its output without end, and the client reads slowly
- **THEN** the client receives an explicit incomplete-output outcome instead of staying attached

## MODIFIED Requirements

### Requirement: Truthful process completion
The system SHALL distinguish failure to start, normal exit with its status, termination by signal, output failure and loss of the control channel. It SHALL NOT report complete output or a confirmed exit when those outcomes cannot be established. Completion SHALL be bounded even when another process retains an output pipe, except while the client of a foreground process holds back its output, as "Complete output for a slow client" describes.

#### Scenario: Process exits after output
- **WHEN** a process terminates and its output streams finish successfully
- **THEN** the caller receives its termination result after the output observed for that process

#### Scenario: Output pipe remains open
- **WHEN** the main process exits but an inherited output pipe does not close within the documented bound
- **THEN** the caller receives an explicit incomplete-output outcome rather than waiting indefinitely or reporting complete output

#### Scenario: Guest or channel disappears
- **WHEN** the guest exits or its control channel fails while a process outcome is pending
- **THEN** affected operations fail with an uncertain outcome and do not invent an exit status
