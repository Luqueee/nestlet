# Tasks

## 1. Review

- [x] 1.1 Human review of the proposed entry point, scenarios and resource implications before implementation.

## 2. Implementation

- [x] 2.1 Add an explicit real-conformance mode to `scripts/verify.sh` that invokes the rig, forwards arguments and preserves exit status without requiring unrelated local-check prerequisites.
- [x] 2.2 Cover option forwarding, exit statuses 0/1/2, and unchanged local/integration behavior in `scripts/test-verify.sh`.
- [x] 2.3 Update developer documentation to identify the verification script as the entry point, while retaining direct rig diagnostics.

## 3. Verification

- [x] 3.1 Run the script regression fixtures and relevant checks; report any missing prerequisites and untested real-host scope.
