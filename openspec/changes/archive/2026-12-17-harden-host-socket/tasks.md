## 1. Review
- [x] 1.1 Review the threat model and the decision to leave per-machine secrets out before implementation.

## 2. Host
- [x] 2.1 Filter the Unix incoming stream by peer uid in `host_grpc.rs`, with the pure `peer_allowed` function, a log line and unit tests (same uid, another uid, root, unreadable credentials).

## 3. Documentation
- [x] 3.1 Warn on `DialTCP` in the Go SDK comment and README; state the Unix-only listener and the peer check in `docs/machines/README.md` ("What is and is not enforced"), and drop the finding that says no check exists.

## 4. Closure
- [x] 4.1 Run the standard checks and the real conformance suite (same-user connections still work); strict OpenSpec validation.
