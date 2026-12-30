## ADDED Requirements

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
