## ADDED Requirements

### Requirement: Unread output affects only its process
A client that does not read the output of its process SHALL NOT delay an operation of another client connection on the same machine, including starting a process, copying a file and stopping or destroying the machine. The unread process SHALL still be backpressured. The host SHALL limit the processes attached to one machine to a documented number above the number the guest runs at once, and SHALL refuse the next one with an explicit resource outcome.

#### Scenario: Clients that pause
- **WHEN** as many clients as the guest can run processes have stopped reading their output, short of one
- **THEN** a new process starts and answers, and each paused client that reads again receives its complete output and exit status

#### Scenario: Too many attached processes
- **WHEN** the documented number of processes is attached to a machine and another one is requested
- **THEN** it is refused with a resource-exhausted outcome and the attached processes are unaffected

### Requirement: Unread input affects only its process
A process that does not read its standard input SHALL NOT delay another operation on the same machine, or another call on the client's connection to the host, including starting a process, copying a file and stopping or destroying the machine. The sender of that input SHALL still be backpressured, and the guest SHALL hold a documented, bounded amount of unread input for each process. A guest agent older than this requirement is served as before.

#### Scenario: Processes that do not read
- **WHEN** as many processes as the guest can run, short of one, are sent input that they do not read
- **THEN** a new process starts and answers and a file can be copied

#### Scenario: Reading later
- **WHEN** a process starts to read its input after its sender has been blocked
- **THEN** it receives every byte

#### Scenario: One connection for all calls
- **WHEN** a client's processes do not read the input it sends on one connection
- **THEN** its other calls on that connection are answered
