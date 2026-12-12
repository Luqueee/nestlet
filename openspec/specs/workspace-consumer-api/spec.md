# workspace-consumer-api Specification

## Purpose

Let a consumer go from a local OCI layout to a command's exit status and captured output with a short, bounded sequence of calls, without weakening the lifecycle, cache and cleanup contracts of the lower-level runtime.

## Requirements

### Requirement: Short image-to-command path
The runtime SHALL let a caller configure host assets once, prepare an image from a local OCI layout, start a workspace from the prepared image that is ready to run commands, and run an explicit argv in it to completion, without the caller sequencing disk preparation, control negotiation or log sinks.
#### Scenario: Run a command in an image
- **WHEN** a caller configures valid host assets, prepares a layout, starts a workspace from the result and runs an argv
- **THEN** the caller receives the exit status and the captured stdout and stderr of that command

#### Scenario: Reusing preparation
- **WHEN** a caller prepares the same layout again with unchanged host assets
- **THEN** the shared verified cache is reused as defined for cached preparation, and each started workspace still has independent writable resources

### Requirement: Fail early on missing host assets
Configuring host assets SHALL verify that every required path exists as a regular file or directory of the expected kind, and that each required external tool resolves to an executable, before any preparation starts. An error SHALL name the missing item.
#### Scenario: Missing tool
- **WHEN** a required tool is neither supplied nor found on the search path
- **THEN** configuration fails and names that tool without creating any resources

### Requirement: Default image command as data
A prepared image SHALL expose the argv formed by the image configuration's ENTRYPOINT followed by CMD, or none when both are absent. Exposing it SHALL NOT start any process, and no preparation or start operation SHALL run it.
#### Scenario: Declared defaults
- **WHEN** an image declares ENTRYPOINT and CMD and is prepared and started
- **THEN** the default argv is available to the caller and no image command has run until the caller passes an argv to run

### Requirement: Bounded captured output
Running a command to completion SHALL capture stdout and stderr up to a limit per stream (default 16 MiB) and SHALL fail with an output-limit error, requesting termination of the execution, when either stream exceeds it. Captured bytes SHALL be returned exactly as received, including non-UTF-8 data.
#### Scenario: Output over the limit
- **WHEN** a command writes more than the configured limit to stdout
- **THEN** the call fails with an output-limit error, the execution is asked to stop, and no truncated output is presented as complete

#### Scenario: Binary output
- **WHEN** a command writes bytes that are not valid UTF-8
- **THEN** the captured bytes are identical to those written

### Requirement: Bounded run duration
Running a command to completion SHALL apply a wall-clock deadline (default 5 minutes). On expiry it SHALL request termination of that execution and report a timeout that states whether termination was confirmed.
#### Scenario: Command exceeds deadline
- **WHEN** a command is still running when the deadline passes
- **THEN** the call reports a timeout, requests the execution to stop, and does not claim the command finished

### Requirement: Truthful completion outcome
A run SHALL return an exit status only when the guest confirmed termination with all output delivered. An output failure or an uncertain outcome SHALL be reported as an error carrying the reported reason, never as a status.
#### Scenario: Uncertain outcome
- **WHEN** observation ends without a confirmed complete outcome
- **THEN** the call returns an error describing the uncertain outcome and no exit status

### Requirement: Existing error and cleanup contracts preserved
Preparation and workspace start through this path SHALL surface the same errors, retained resources and cleanup-retry operations as the lower-level operations, and SHALL NOT hide a retained workspace or input behind a generic error.
#### Scenario: Cleanup failure on start
- **WHEN** starting a workspace fails and cleanup of an owned resource also fails
- **THEN** the caller receives both failures and the retained resource needed to retry cleanup
