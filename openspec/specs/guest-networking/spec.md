# guest-networking Specification

## Purpose

Define optional connectivity for guest workloads and explicit host access to guest services without implying network-policy enforcement or unverified platform support.

## Requirements

### Requirement: Explicitly enabled guest network
The workspace SHALL remain disconnected by default. When the caller explicitly enables networking on a supported configuration, a guest configured with the required networking and resolver facilities SHALL be able to resolve names and make outbound TCP connections. Detected network setup failures SHALL be reported without claiming that applications are ready. The documentation SHALL identify required guest networking and resolver configuration.

#### Scenario: Default workspace
- **WHEN** a workspace starts without enabling networking
- **THEN** the runtime does not attach a guest network device

#### Scenario: Guest client connects
- **WHEN** networking is enabled and a configured guest resolves and connects to an available endpoint
- **THEN** it receives the endpoint's response without requiring a host application proxy

#### Scenario: Guest readiness is not network readiness
- **WHEN** guest control is ready but its network or application is not ready
- **THEN** the runtime does not report that network or application readiness has been established

### Requirement: Explicit host service forwarding
The caller SHALL be able to configure a TCP forwarding rule from an explicit IPv4 host loopback address and port to a guest address and port before starting the workspace. The runtime SHALL report the host endpoint only after its listener is successfully established; forwarding SHALL NOT imply guest application readiness. Rules SHALL NOT listen on non-loopback interfaces in this capability.

#### Scenario: Access a guest API
- **WHEN** a forwarded guest TCP service is listening and the caller connects to the configured host endpoint
- **THEN** the service receives the connection and the caller receives its response

#### Scenario: Port already in use
- **WHEN** another process owns the requested host address and port
- **THEN** workspace startup fails with an actionable binding error and attempts cleanup without affecting that process

#### Scenario: Application is not listening
- **WHEN** the host forwarding listener exists but the guest service has not started
- **THEN** the connection fails or remains subject to its connection deadline and is not reported as service readiness

### Requirement: Cooperative HTTP proxy configuration
The caller SHALL be able to provide HTTP and HTTPS proxy settings to an opted-in guest process before it starts. Explicit process environment values SHALL take precedence, without overriding unrelated values. Proxy settings SHALL NOT be represented as mandatory routing, a DNS policy, or a restriction on clients that ignore them. Diagnostics SHALL NOT include sensitive proxy settings.

#### Scenario: Cooperating HTTP client
- **WHEN** a process opts in to configured proxy settings and its HTTP client honors them
- **THEN** its HTTP and HTTPS requests can use the configured proxy

#### Scenario: Explicit process override
- **WHEN** an opted-in process explicitly supplies a proxy variable that conflicts with a workspace proxy value
- **THEN** the process's explicit value takes precedence

#### Scenario: Non-cooperating client
- **WHEN** a process ignores proxy settings
- **THEN** the runtime does not claim that its traffic passed through the proxy

### Requirement: Instance-scoped networking lifecycle
Forwarding and other host resources owned for a workspace SHALL remain associated with that instance, SHALL NOT affect another workspace, and SHALL be released on confirmed stop or partial startup cleanup. Failed or unconfirmed cleanup SHALL be reported rather than represented as successful.

#### Scenario: Two concurrent workspaces
- **WHEN** two workspaces use distinct host forwarding endpoints and one is stopped
- **THEN** its endpoint is released and the other workspace remains independently reachable

#### Scenario: Startup fails after resources are acquired
- **WHEN** a later startup stage fails after network resources are acquired
- **THEN** the runtime attempts to release only those resources it owns and reports any additional cleanup failure

### Requirement: Network verification scope
The implementation SHALL provide deterministic tests and an opt-in real-guest test using controlled endpoints, bounded timeouts and certificate validation. Documentation SHALL state tested hosts, guests, dependencies and limitations, and SHALL NOT claim proxy enforcement, Docker integration or untested platform support.

#### Scenario: Controlled real guest
- **WHEN** the opt-in test runs with all prerequisites
- **THEN** it verifies guest DNS and HTTP(S), confirms proxy traffic through a controlled proxy, and accesses a guest API through the host listener using bounded timeouts and HTTPS certificate validation

#### Scenario: Missing guest or host prerequisite
- **WHEN** a required fixture, executable, network facility or accelerator is unavailable
- **THEN** the test reports the missing prerequisite rather than claiming success

#### Scenario: Unverified host or policy
- **WHEN** only a particular host or cooperative proxy behavior has been tested
- **THEN** documentation does not present other hosts or mandatory proxy routing as verified
