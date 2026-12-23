## ADDED Requirements

### Requirement: Refused pulls name the image
When a registry refuses a pull or has no such image, the failure SHALL carry the full image reference as structured metadata, and the SDK error message SHALL name it. For a refusal, the message SHALL say that the image does not exist or that the host has no access to it. The CLI SHALL print that reason. The SDKs SHALL NOT expose the text of the registry or of the host.

#### Scenario: Misspelled image
- **WHEN** a caller starts a machine from `app:latest` and Docker Hub refuses it
- **THEN** the message names `docker.io/library/app:latest` and says that it does not exist or that the host has no access to it

#### Scenario: Misspelled image in the CLI
- **WHEN** a caller uses `nestlet run app` and Docker Hub refuses the image
- **THEN** the CLI says that the image does not exist or that the host has no access to it, and exits nonzero

#### Scenario: Missing tag
- **WHEN** the registry has the repository but not the tag
- **THEN** the message names the reference and says that it does not exist

#### Scenario: Host that does not name the image
- **WHEN** the host sends the failure without the image reference
- **THEN** the SDK reports the same kind and code, and the message does not name an image
