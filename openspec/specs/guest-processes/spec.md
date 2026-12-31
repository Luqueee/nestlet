# guest-processes Specification

## Purpose

Define how a caller starts, observes and stops owned guest processes for commands and long-lived services while preserving output and reporting uncertain outcomes truthfully.

## Requirements

### Requirement: Explicit guest process start
The workspace SHALL accept an executable and argument vector, working directory and environment for a guest process. It SHALL not implicitly interpret the command through a shell. It SHALL report a start failure when the requested process cannot be started, and SHALL NOT represent guest control readiness as application readiness.

#### Scenario: Command starts with explicit context
- **WHEN** the caller starts an executable with arguments, working directory and environment in a ready workspace
- **THEN** the process receives the requested context and the caller can observe its output and termination

#### Scenario: Executable or working directory is unavailable
- **WHEN** the executable cannot be started or the requested working directory is unavailable
- **THEN** start reports an actionable failure rather than a successful process handle

### Requirement: Concurrent owned processes
A workspace SHALL support multiple independently observable guest processes. Events and stop requests SHALL be associated with the process that owns them, and stopping one SHALL NOT terminate another independently started process.

#### Scenario: Two concurrent commands
- **WHEN** two commands execute in one workspace and one is stopped
- **THEN** its output and termination are associated with that command and the other command remains independently observable

### Requirement: Process log delivery
A process started in streaming mode SHALL forward its stdout and stderr to the corresponding host output streams by default. The caller SHALL be able to explicitly ignore logs or provide separate byte callbacks for stdout and stderr. The requested log handling SHALL be established before the process starts so its first output is not missed. Explicitly ignored logs are not observed and SHALL be handled without unbounded buffering.
 
#### Scenario: Default output
- **WHEN** a caller starts a service without choosing a log mode
- **THEN** stdout is forwarded to host stdout and stderr to host stderr
 
#### Scenario: Explicitly ignored logs
- **WHEN** a caller chooses to ignore a service's logs
- **THEN** neither stream is forwarded or delivered to callbacks, and output does not accumulate without bound
 
#### Scenario: Output immediately after start
- **WHEN** a service writes to stdout or stderr immediately after starting with callbacks configured
- **THEN** the matching callback receives the output from the beginning of that stream

### Requirement: Binary output and bounded streaming
The system SHALL preserve stdout and stderr bytes in order within each stream while observation remains active. It SHALL apply bounded buffering and explicit backpressure or report an output failure; it SHALL NOT silently drop or corrupt output. A slow or abandoned output consumer SHALL NOT cause unbounded host or guest memory use. Separate stdout and stderr streams SHALL NOT imply a total ordering between them.

#### Scenario: Arbitrary binary output
- **WHEN** a process writes invalid UTF-8 bytes or a multibyte character split across chunks
- **THEN** the caller receives the original bytes in order for the appropriate stream

#### Scenario: Slow consumer
- **WHEN** a process produces output faster than its caller consumes it
- **THEN** buffering remains bounded and the process is backpressured or an explicit output failure is reported

#### Scenario: Output exceeds a collection limit
- **WHEN** a convenience operation collecting output reaches its documented bound
- **THEN** it reports the limit rather than silently presenting truncated output as complete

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

### Requirement: Controlled process termination
The caller SHALL be able to request bounded termination of an owned process and observe whether termination is confirmed. The operation SHALL NOT signal unrelated host processes or other independently started guest processes. Any scope limitations for descendant processes SHALL be documented and an unconfirmed termination SHALL NOT be reported as success.

#### Scenario: Stop a long-lived process
- **WHEN** the caller stops an owned running process and its termination is confirmed
- **THEN** the stop operation succeeds and the process reports its termination

#### Scenario: Termination cannot be confirmed
- **WHEN** the control channel is lost or the termination deadline expires before termination is confirmed
- **THEN** the stop operation reports an uncertain outcome rather than success

### Requirement: Explicit verification scope
The implementation SHALL provide deterministic process and protocol tests and an opt-in real-guest test. Documentation SHALL state the exercised host, guest, transport, prerequisites and limitations, and SHALL NOT claim application readiness, an isolation boundary or untested platform support.

#### Scenario: Controlled real guest
- **WHEN** the real-guest verification is invoked with all required prerequisites
- **THEN** it exercises command execution, streamed output and termination against the owned VM and reports actual failures

#### Scenario: Missing prerequisite
- **WHEN** a required fixture, executable or host facility is unavailable
- **THEN** the real-guest verification reports the missing prerequisite rather than claiming success

### Requirement: Explicit guest terminal execution

A terminal execution SHALL use a guest PTY, connect input and output to it, apply the initial size and later resize events, and deliver terminal interrupt semantics to the guest foreground process. Streams SHALL remain bounded with backpressure. Existing noninteractive execution SHALL retain captured-output behavior and closed stdin.

#### Scenario: Exercise guest terminal behavior
- **WHEN** a caller attaches to an interactive guest shell, types a command, resizes the terminal and interrupts a foreground process
- **THEN** the shell receives the command, guest terminal size changes, and Ctrl-C interrupts the foreground process without tearing down the client terminal

#### Scenario: End of attachment
- **WHEN** the guest exits or attachment fails
- **THEN** the CLI restores the caller's terminal mode and returns only a confirmed guest exit status or an explicit failure

### Requirement: Prompt process completion
On a Linux guest whose kernel can notify the agent of a process exit, the system SHALL report the result of a process when it has exited and its output has ended, without waiting for a periodic check. Without that notification the result SHALL still be reported within the interval of the periodic check. Neither path SHALL report the result before the output observed for that process.

#### Scenario: Command that ends at once
- **WHEN** the guest kernel notifies process exits and a caller runs a command that exits immediately in a ready machine
- **THEN** its result does not wait for the agent's next periodic check

#### Scenario: Exit after the output closed
- **WHEN** the guest kernel notifies process exits and a process closes its output and exits later
- **THEN** the result is reported at the exit, with the exit status of that process

#### Scenario: Kernel without exit notification
- **WHEN** the guest kernel cannot notify the agent of a process exit
- **THEN** the command still completes with its exit status and complete output

### Requirement: Complete output for a slow client
On a Linux guest, the time a foreground process has to end its output after it exits SHALL NOT run while the client holds back output, until the agent has read a documented amount after the exit. That amount SHALL cover what the process can leave in output pipes of the default size. Past it the wait SHALL be bounded as for any other process, and SHALL end when the client disconnects or the process is stopped.

#### Scenario: Client that pauses
- **WHEN** a command with output pipes of the default size exits while its client is not reading, leaves no other process holding its output open, and the client reads again later than the documented bound
- **THEN** the client receives the complete output of the command and its exit status

#### Scenario: Endless writer in the background
- **WHEN** a command exits and leaves a process that writes to its output without end, and the client reads slowly
- **THEN** the client receives an explicit incomplete-output outcome instead of staying attached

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

### Requirement: Input that a process does not take
On a Linux guest whose agent is newer than 0.7.14, a foreground process without a terminal that closes its standard input, or that ends before it reads all of it, SHALL NOT be terminated or reported as failed for that reason. The input it does not take SHALL be discarded, and the client SHALL receive its output and its exit status.

#### Scenario: Process ends with input left
- **WHEN** a command ends while its client is still sending input
- **THEN** the client receives the output of the command and its exit status

#### Scenario: Process closes its input and continues
- **WHEN** a command closes its standard input and keeps running while its client is still sending input
- **THEN** the command runs to its end, and the client receives its output and its exit status
