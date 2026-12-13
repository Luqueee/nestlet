# Spec Delta

## ADDED Requirements

### Requirement: Backend-specific host requirements
A private host launch SHALL require what the selected backend needs: for `qemu`, Linux x64 and an accessible `/dev/kvm`; for `vz`, macOS arm64. Otherwise it SHALL fail before starting any process and name the missing requirement.

#### Scenario: Backend does not fit the host
- **WHEN** a private launch selects `vz` on a non-macOS or non-arm64 host, or `qemu` on a host without `/dev/kvm`
- **THEN** the client fails before starting any process and names the missing requirement

#### Scenario: Backend fits the host
- **WHEN** a private launch selects `vz` on macOS arm64 with an absolute helper path
- **THEN** the client writes the backend section to the owner-only host configuration and launches the host
