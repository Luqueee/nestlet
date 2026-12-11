# Design

## Context

See `proposal.md` for the motivation and scope. Nestlet is a new local project, not yet a Git repository or a Rust runtime. Its separate QEMU experiment is not a dependency or migration target for this change, nor evidence of isolation or platform support. The initial architecture must remain useful before component names, interfaces, licensing and deployment targets have been chosen.

## Goals / Non-Goals

**Goals:**

- Make workspace membership and directed dependency permissions explicit, reviewable and mechanically checked against Cargo's view of the project.
- Give humans and agents the same actionable, deterministic failures, while stating exactly what the analysis does and does not prove.
- Select existing tooling on evidence and add only the enforcement missing from a suitable tool.
- Make changes to behavioral and architectural contracts traceable to OpenSpec and verifiable in CI.

**Non-Goals:**

- Establishing a runtime, transport, public API, wire protocol, security boundary, supported platforms or license.
- Creating placeholder crates to fill a diagram, treating a proposed component as an approved design, or defining arbitrary architectural layers.
- Proving all Rust program behavior, dependency safety, compatibility or security from static metadata.

## Decisions

### Repository shape and Rust baseline

The implemented workspace starts with the smallest real member needed to deliver and test the policy checks; create another member only when it has a concrete responsibility and code. Use Cargo's workspace manifest and resolver appropriate to the pinned Rust toolchain, explicit members, a checked-in toolchain pin and lockfile, and the same commands locally and in CI. The exact policy-checker location is chosen after tool evaluation; it may be a small workspace tool or configuration for an existing tool, not an empty crate.

The following is a **conditional target**, not a list of files or crates to generate. Paths are illustrative; create a directory only when its responsibility exists.

```text
nestlet/
├── Cargo.toml                 # workspace and shared package settings
├── Cargo.lock                 # resolved workspace dependencies
├── rust-toolchain.toml        # pinned toolchain and required components
├── openspec/                  # configuration, canonical specs, changes
├── <policy-file>              # reviewed package owners, edges, exceptions
├── <policy-checks>/           # only if evaluation finds a verified gap
│   └── <fixtures>/            # real positive and negative policy cases
├── <ci-configuration>         # when a CI platform is actually configured
└── <component>/               # only when a justified component is implemented
```

Pin the toolchain and external check tools to explicit versions, document installation and prerequisites, and update them through review. Use `cargo metadata --format-version 1` with locked resolution as the source for actual workspace members, package identities and resolved dependency edges; do not infer package identity or ownership from directory names. Checks must detect unregistered members, stale policy entries, denied edges and stale exceptions. Use explicit package identities and dependency kinds so renamed dependencies are not mistaken for different packages. Where metadata lacks a needed distinction, document and test that limitation rather than infer a guarantee.

The baseline commands cover formatting (`cargo fmt --all -- --check`), compilation (`cargo check --workspace --all-targets --locked`), linting (`cargo clippy --workspace --all-targets --locked` with a reviewed warning policy), tests (`cargo test --workspace --locked`), policy fixtures and the architecture check. Dependency policy uses a mature pinned tool, chosen for the required checks, with explicit configuration; advisories and license rules must not be represented as passing if their database, policy or project license is unavailable. These commands exercise the selected host and default features, not every target and feature combination. Add explicitly supported feature/target combinations to a documented matrix as they are established; do not claim matrix coverage before it runs. A genuinely empty workspace must not be reported as a successful Rust build: report the check as inapplicable until a real member exists.

### Directed policy and evidence

Each actual workspace package has an explicit owner and permissions for its direct workspace dependencies. No implicit permission follows from a shared owner or transitive dependency. An absent edge is denied; new members and stale registrations fail closed. Policy validation also rejects unknown package references, conflicting entries and malformed exceptions. External dependencies are governed by the selected dependency-policy tool and an explicit, reviewed policy; the architecture checker must not silently claim to inspect more than its configured scope.

Illustrative data model, not a required file format or approved package topology:

```text
packages:
  alpha: { owner: team-a }
  beta:  { owner: team-b }
allow:
  - { from: alpha, to: beta, kind: normal }
exceptions:
  - { from: beta, to: alpha, kind: dev, reason: "fixture needs adapter",
      approval: "review-record-reference", expires: "2030-01-01" }
```

The package identifiers in actual policy must resolve unambiguously to Cargo package identities; these names merely illustrate the direction and are not proposed Nestlet crates. Dependency kinds `normal`, `dev` and `build` are separate permissions, including target-specific edges. The selected analysis mode and feature/target set are part of the check's reported context. If the policy promises to cover inactive feature or target edges, inspect manifest declarations as well as appropriate metadata resolutions, and verify that coverage with fixtures; otherwise explicitly report which configurations are not analyzed. Build scripts and proc macros may execute code, and metadata cannot establish their behavior. Cargo features unify in ways that depend on the resolved graph; `cfg`, optional dependencies, platform predicates, generated code and macro expansion can change effective code or edges. A manifest-level edge can be conservatively rejected even when inactive in one build; a selected resolution can miss another configuration. Neither mode proves source-level imports, reachability, runtime isolation, security or all possible configurations. Document the chosen mode and its false-positive and false-negative boundaries.

Exceptions identify the exact rule and subject, a reason, an accountable owner, and an expiration or review date. Local checks validate applicability and report review pending; neither policy text nor a reference proves approval. Integration requires verifiable evidence of actual human review through the configured review platform and fails closed if that evidence or platform is unavailable. Before a review platform exists, exceptions remain pending and are not authorized for integration. Expired, invalid and unused exceptions fail; when a finding disappears, remove its exception.

### Tool selection and diagnostics

Evaluate `arch-lint` alongside at least one suitable existing alternative against the same versioned, minimal Rust fixture workspace and the intended policy. Include allowed and forbidden edges, unregistered and stale members, renamed packages, normal/dev/build kinds, target conditions, optional features, malformed policy, and exception expiry and non-use. Exercise deterministic output, failure exit status, machine-readable reporting and actual behavior under the chosen metadata configuration. Record tool versions, commands, results and known limitations; do not assume capabilities from a name or documentation alone.

Adopt the simplest maintained candidate that demonstrably meets the required contracts, operates with pinned reproducible inputs, and has acceptable documented limitations. If no candidate meets them, choose the best-fitting mature building blocks and implement only the gaps proved by those fixtures. A wrapper is justified only by a specific missing contract; do not build a parallel general-purpose linter. If a candidate cannot expose data needed for a reliable diagnostic or enforcement, do not claim it supports that contract. Tool availability and dependency acquisition failures are errors, not successful checks.

Diagnostics have a documented, versioned machine-readable format and a human rendering derived from the same findings. Each finding includes a stable rule identifier, severity, concise message, relevant package and edge or policy location when known, actionable remediation and analysis context. Sort findings by a documented stable key; use a nonzero exit status for violations or inability to analyze and distinguish those categories in structured output. For example, the following is illustrative rather than an already implemented schema:

```json
{"format_version":1,"rule":"ARCH-DENIED-EDGE","severity":"error","from":"beta","to":"alpha","kind":"normal","message":"Dependency is not permitted","remediation":"Remove the dependency or request a reviewed policy change"}
```

Do not make machine consumers parse prose; changes to identifiers or the schema require an explicit compatibility decision and fixture coverage. Fixtures assert meaningful rule IDs, locations and exit behavior, including tool errors, not incidental ordering or exact prose except where the output contract requires it. The check is designed for repair by either a contributor or an agent, but never silently edits policy or grants its own exception.

### Contract governance and verification

| Contract surface | Change authority and evidence | What checks establish |
| --- | --- | --- |
| Observable behavior and architecture policy | OpenSpec change and reviewed scenarios before implementation; update canonical specs through the OpenSpec workflow | Scenarios, policy fixtures and real checks verify the behavior they actually exercise |
| Public API and wire formats, if later introduced | Explicit reviewed spec and compatibility policy before exposure; no API or protocol is approved here | Consumer/contract and interoperability tests on supported versions and platforms; static policy alone proves neither compatibility nor support |
| Security and isolation | Explicit threat model, trust boundaries and security review before a security claim | Relevant adversarial/integration tests and documented limits; workspace boundaries are engineering controls, not a sandbox or security guarantee |
| Agent instructions and diagnostics | Repository instructions point to canonical specs, commands and review rules; humans review policy and exceptions | Deterministic fixtures and CI check the stated diagnostics and rules; agents cannot approve their own exceptions |
| CI and dependency policy | Reviewed pinned tools and configurations; platform-specific setup is introduced only when available | Required jobs report actual executed checks and their scope, and failures or unavailable prerequisites cannot masquerade as success |

CI invokes the same documented commands as local development, runs the policy check and its positive, negative and error-path fixtures, validates OpenSpec changes where applicable, and clearly distinguishes failed, skipped and inapplicable checks. Configure branch protection and required checks only when a hosting platform exists and an authorized human chooses the settings; a CI file alone does not enforce review. No placeholder job, default-success fallback, or claim that a nonexistent platform, runtime integration or security test was checked. Preserve evidence of actual tool versions and evaluated configuration in CI output.

## Risks / Trade-offs

- **Incomplete Rust semantics:** A manageable metadata/manifest analysis is not the compiler's full semantic model. Publish configuration coverage and limitations, test representative edge cases, and expand only against a demonstrated requirement.
- **Tool mismatch or maintenance risk:** An attractive analyzer may not support Rust's dependency distinctions or structured output. The fixture comparison gates adoption; pinned versions and reviewed updates reduce drift but need maintenance.
- **Policy friction and exceptions:** Deny-by-default requires registration and review for legitimate changes. Exact, time-bounded exceptions allow necessary deviations without silently normalizing them; human review remains a process control, not a machine-verifiable claim by default.
- **Reproducibility versus fresh advisories:** Pinned tools and locked dependencies make runs repeatable, while vulnerability data changes. Record the data source and its freshness; fail or explicitly report unavailable advisory data according to the reviewed policy rather than asserting a clean result.
- **Premature guarantees:** A host-only CI run, an OpenSpec artifact or a passing architecture check does not demonstrate portability, public compatibility or VM isolation. Add those claims only with a defined scope and actual evidence.
