## ADDED Requirements

### Requirement: Input that a process does not take
On a Linux guest, a foreground process without a terminal that closes its standard input, or that ends before it reads all of it, SHALL NOT be terminated or reported as failed for that reason. The input it does not take SHALL be discarded, and the client SHALL receive its output and its exit status.

#### Scenario: Process ends with input left
- **WHEN** a command ends while its client is still sending input
- **THEN** the client receives the output of the command and its exit status

#### Scenario: Process closes its input and continues
- **WHEN** a command closes its standard input and keeps running while its client is still sending input
- **THEN** the command runs to its end, and the client receives its output and its exit status
