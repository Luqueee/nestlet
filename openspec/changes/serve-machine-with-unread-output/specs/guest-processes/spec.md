## ADDED Requirements

### Requirement: Unread output affects only its process
A client that does not read the output of its process SHALL NOT delay another operation on the same machine, including starting a process, copying a file and stopping or destroying the machine. The unread process SHALL still be backpressured. The host SHALL limit the processes attached to one machine to a documented number above the number the guest runs at once, and SHALL refuse the next one with an explicit resource outcome.

#### Scenario: Clients that pause
- **WHEN** as many clients as the guest can run processes have stopped reading their output, short of one
- **THEN** a new process starts and answers, and each paused client that reads again receives its complete output and exit status

#### Scenario: Too many attached processes
- **WHEN** the documented number of processes is attached to a machine and another one is requested
- **THEN** it is refused with a resource-exhausted outcome and the attached processes are unaffected
