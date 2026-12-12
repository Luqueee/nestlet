## ADDED Requirements

### Requirement: Explicit guest terminal execution

A terminal execution SHALL use a guest PTY, connect input and output to it, apply the initial size and later resize events, and deliver terminal interrupt semantics to the guest foreground process. Streams SHALL remain bounded with backpressure. Existing noninteractive execution SHALL retain captured-output behavior and closed stdin.

#### Scenario: Exercise guest terminal behavior
- **WHEN** a caller attaches to an interactive guest shell, types a command, resizes the terminal and interrupts a foreground process
- **THEN** the shell receives the command, guest terminal size changes, and Ctrl-C interrupts the foreground process without tearing down the client terminal

#### Scenario: End of attachment
- **WHEN** the guest exits or attachment fails
- **THEN** the CLI restores the caller's terminal mode and returns only a confirmed guest exit status or an explicit failure
