# build-plans Specification

## Purpose

Let any SDK request an image build without implementing Dockerfile rendering or build-context rules.

## Requirements

### Requirement: Structured build plan
The host SHALL accept a build as a structured plan: base image, ordered steps (copy, run, env, workdir, user, entrypoint, command, labels), build arguments, ignore patterns and a stream of context files. The host SHALL render and execute it in the isolated build VM. SDKs SHALL send the plan and the files and SHALL NOT render a Dockerfile.

#### Scenario: Same plan, same result
- **WHEN** two SDKs submit the same plan and files
- **THEN** the resulting images have the same configuration and layer contents

### Requirement: Host-applied context rules
Ignore patterns and path safety (no entry outside the context, no special files) SHALL be applied by the host to the received files. A violating context SHALL be refused before any step runs.

#### Scenario: Escaping path
- **WHEN** a file entry would land outside the context
- **THEN** the build is refused and nothing is built

### Requirement: Existing Dockerfile input
A caller MAY still submit a Dockerfile text instead of steps; the host SHALL then apply the same context rules and isolation.

#### Scenario: Dockerfile text
- **WHEN** a Dockerfile text and a context are submitted
- **THEN** the build follows the same isolation and limits as a plan
