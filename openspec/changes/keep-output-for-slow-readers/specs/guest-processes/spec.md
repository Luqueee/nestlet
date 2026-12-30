## ADDED Requirements

### Requirement: Complete output for a slow client
On a Linux guest, the time a foreground process has to end its output after it exits SHALL NOT run while the client holds back output that the process wrote before it exited. The wait SHALL remain bounded once that output has been delivered, and SHALL end when the client disconnects or the process is stopped.

#### Scenario: Client that pauses
- **WHEN** a command exits while its client is not reading, and the client reads again later than the documented bound
- **THEN** the client receives the complete output of the command and its exit status

#### Scenario: Endless writer in the background
- **WHEN** a command exits and leaves a process that writes to its output without end, and the client reads slowly
- **THEN** the client receives an explicit incomplete-output outcome instead of staying attached
