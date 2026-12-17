# test-rig Specification

## Purpose

Run the real-host conformance scenarios of both SDKs across local and SSH nodes with isolated units and honest merged results, replacing the lab shell scripts only after parity.

## Requirements

### Requirement: Nodes come from the environment
The rig SHALL take its nodes only from environment variables and SHALL NOT contain the name, address or layout of any machine. An unset, unparsable or inconsistent variable SHALL stop the run before any work starts and name the variable.

#### Scenario: A node is described by variables
- **WHEN** `NESTLET_RIG_NODES` lists a node and its SSH destination, vCPU, memory, runners, environment file and work directory are set
- **THEN** the rig can schedule work on it

#### Scenario: A variable is missing
- **WHEN** a listed node has no vCPU budget
- **THEN** the run stops before starting any unit
- **AND** the message names the missing variable

### Requirement: Work is a scenario, taken by capacity
The rig SHALL treat one scenario of one SDK as a unit of work and SHALL give each unit to a node that has a free slot. A node's slots SHALL NOT exceed its configured vCPU and memory budget. Units with the longest recorded duration SHALL be taken first.

#### Scenario: A faster node takes more units
- **WHEN** two nodes have different numbers of slots
- **THEN** the one with more slots runs proportionally more units in the same run

#### Scenario: A budget bounds concurrency
- **WHEN** a node's budget allows two slots
- **THEN** no more than two units run on it at once

### Requirement: Units are isolated
Each unit SHALL run in a private user, mount and PID namespace with its own writable view of the lab store, image catalog, build directory, cache and temporary directory, so that units on one node do not share QEMU processes or state, and the lab store itself is not modified.

#### Scenario: Two units on one node
- **WHEN** two units run at once on a node
- **THEN** neither sees the other's QEMU processes
- **AND** the lab store is byte-identical afterwards

#### Scenario: A unit is cancelled
- **WHEN** a unit is cancelled or times out
- **THEN** every process it started, including its QEMU guests, is gone

### Requirement: Remote nodes need no daemon
The rig SHALL drive a remote node through an agent started over SSH that talks on standard input and output. The agent SHALL refuse to serve when its protocol version or the digests of its binaries differ from the coordinator's.

#### Scenario: Mismatched binaries
- **WHEN** a node's runner binary does not match the revision under test
- **THEN** the node is refused with a message saying which binary
- **AND** no unit is sent to it

### Requirement: Results are merged and honest
The rig SHALL merge the outcomes into one report per SDK in the format the runners write, SHALL print a table of passed, failed and skipped scenarios and wall time, and SHALL exit 0 only when every unit passed or was skipped for a stated reason. A failed scenario SHALL NOT be retried. A unit whose node was lost SHALL be run again on another node at most twice and marked as retried.

#### Scenario: A scenario fails
- **WHEN** one scenario fails on a node
- **THEN** the run exits with status 1
- **AND** the report names the scenario, the node and the reason

#### Scenario: A node is lost
- **WHEN** a node disappears while running a unit
- **THEN** the unit runs on another node
- **AND** the report marks it as retried

### Requirement: The shell scripts are replaced only after parity
`scripts/real-sandbox.sh` and `scripts/real-conformance.sh` SHALL be removed only after the rig has run the real-host suite through both SDKs on the lab machine with matching outcomes by scenario ID for scenarios applicable to the real host, and a shorter or equal wall time. Scenarios exclusive to fake hosts are excluded from this comparison and need not appear in the rig's report.

#### Scenario: Parity run
- **WHEN** the rig runs the real-host suite on the lab machine
- **THEN** each scenario applicable to the real host has the same outcome by ID as in the scripts for each SDK
- **AND** fake-only scenarios are not required in the rig's report
