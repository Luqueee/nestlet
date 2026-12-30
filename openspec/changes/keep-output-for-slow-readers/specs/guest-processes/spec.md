## ADDED Requirements

### Requirement: Complete output for a slow client
On a Linux guest, the time a foreground process has to end its output after it exits SHALL NOT run while the client holds back output, until the agent has read a documented amount after the exit. That amount SHALL cover what the process can leave in output pipes of the default size. Past it the wait SHALL be bounded as for any other process, and SHALL end when the client disconnects or the process is stopped.

#### Scenario: Client that pauses
- **WHEN** a command with output pipes of the default size exits while its client is not reading, leaves no other process writing to its output, and the client reads again later than the documented bound
- **THEN** the client receives the complete output of the command and its exit status

#### Scenario: Endless writer in the background
- **WHEN** a command exits and leaves a process that writes to its output without end, and the client reads slowly
- **THEN** the client receives an explicit incomplete-output outcome instead of staying attached
