# Proposal

## Why

Nestlet maintains two host APIs for related VM workloads. The workspace path duplicates lifecycle behavior in the TypeScript SDK and is absent from Go; machines cannot yet replace it without losing interactive execution, workload configuration or loopback forwarding.

## What Changes

- Extend the machine API and Rust host to support the existing workspace workload, terminal, networking, ownership and cleanup behaviors through one machine model.
- Generate Go and TypeScript types and gRPC clients from the canonical contract using standard tooling. The contract must also permit generating clients in other languages without a Nestlet-specific generator. Keep only transport and language-specific resource management in SDKs; policy and lifecycle belong in Rust.
- Migrate the CLI and TypeScript workspace consumers after real-host parity, including error and cleanup behavior, has been demonstrated.
- **BREAKING**: eventually remove `nestlet.host.v1.WorkspacesService` and the TypeScript workspace API, but only after inventorying consumers and obtaining actual human approval of a compatibility and rollout decision; unknown external consumers are not evidence of absence. Until then retain their existing behavior.
- Do not add a Go workspace API, change image entrypoint behavior implicitly, or publish a package as part of this change.

## Capabilities

### New Capabilities

- `machine-workloads`: Execute and manage workspace-equivalent workloads on machines with host-owned lifetime and consistent SDK access.

### Modified Capabilities

None: the new capability adds requirements alongside existing specifications; existing machine and workspace behavior remains in force until an explicitly reviewed compatibility decision permits removal.

## Impact

`api/nestlet/machines/v1`, guest control where required, `nestlet-runtime`, `nestlet-agent`, `nestlet-codegen`, Go and TypeScript SDKs, CLI, conformance scenarios and operator migration guidance. Evaluate removing `nestlet-codegen` when standard generators cover its necessary functions. Removal affects `nestlet.host.v1` callers whose external inventory is currently unknown. Network exposure, process streams and cleanup are security- and data-sensitive and require review and real-host validation.
