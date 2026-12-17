# Tasks

- [ ] 1.1 Review this proposal, its design and the scenarios with a maintainer before implementing.
- [ ] 2.1 Remove the SDK-side copies of the rules the host enforces, one family at a time (mount paths and volume names, process requests, build plans, timeouts and resource ranges, network plans, platform, file bounds, source combinations), moving each shared scenario from a local error to the host reason. Progress: process requests (argv, env, cwd, user, start terminal size) no longer validated in either SDK; the host answers `INVALID_ARGUMENT` and `processes.invalid-start-is-refused` passes on the real host for Go and TypeScript. The resize size check stays in both SDKs because the host ends the process on a resize it refuses. Remaining families: mount paths and volume names, build plan, timeouts and resource ranges, network plan, platform, file bounds, source combinations.
- [x] 2.2 Align the two divergences with the host (`build.timeout_ms = 0`, empty machine `name`) in the protos, generated clients and scenarios. Done in the TypeScript SDK (build `timeoutMs: 0` and empty machine, fork and restore `name` are sent to the host; protos, `nestlet-codegen` helper, generated facade, Go descriptors and unit tests updated). The Go SDK already accepted both. No shared real-host scenario covers them yet.
- [ ] 2.3 Remove the validation options from the protos and the generator once no SDK consumes them; keep `buf lint`, `buf breaking` and the API checks green.
- [ ] 3.1 Decide how the ergonomic layer is produced without `nestlet-codegen`, with a spike on one SDK.
- [ ] 3.2 Replace the generated facade in both SDKs; run shared conformance, SDK checks and the real rig.
- [ ] 3.3 Remove `crates/nestlet-codegen`, its tests, policy entry, scripts and documentation.
- [ ] 4.1 Run repository checks, both SDK checks, strict OpenSpec validation and real-host scenarios; document skipped checks and cleanup.
