# machine-observation Specification

## Purpose

Let a client observe a machine it does not own and give up ownership without destroying the machine, with reclaim verified by the shared conformance scenarios.

## Requirements

### Requirement: Observe a machine without owning it
An SDK SHALL let a client open a machine by id for reading its state without starting an owner stream. An observer SHALL NOT keep the machine alive, change it or destroy it, and closing it SHALL NOT change the machine's lifetime. An observer MAY run a process in the machine, as the CLI's `exec` does; that process neither keeps the machine alive nor changes its lifetime.

#### Scenario: Observe a running machine
- **WHEN** a client opens a running machine by id
- **THEN** the observer reports the machine's id and state
- **AND** the machine's owner is unchanged

#### Scenario: Unknown machine
- **WHEN** a client opens an id that no machine has
- **THEN** the call fails with `not_found`

### Requirement: Give up ownership without destroying
An SDK SHALL let the owner of a machine stop keeping it alive without destroying it. After that the machine SHALL be left to the host's reclaim, and closing the client SHALL NOT destroy it.

#### Scenario: Abandoned machine is reclaimed
- **WHEN** the owner abandons a machine
- **THEN** an observer of that machine reports the state `destroyed` within the host's advertised reclaim bound
- **AND** the host has destroyed the machine, not the SDK

### Requirement: Reclaim is verified by conformance
The conformance suite SHALL contain a scenario for owner reclaim that runs through both SDKs on a real host.

#### Scenario: Neutral reclaim check
- **WHEN** the real-host conformance suite runs in either SDK
- **THEN** the abandon scenario passes in both
