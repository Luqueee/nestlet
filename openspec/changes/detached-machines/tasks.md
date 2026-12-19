## 1. API and host
- [ ] 1.1 `OWNERSHIP_MODE_DETACHED = 3`; the host keeps such a machine until `DeleteMachine` or shutdown; `OwnMachine`/`RenewMachineLease` refuse it
## 2. Clients
- [ ] 2.1 SDKs: create a detached machine; closing or abandoning its handle does not delete it; regenerate
- [ ] 2.2 CLI: `run` detached by default, `--rm`, `--name`, the message after exit
- [ ] 2.3 CLI: `exec`, `stop`, `start`, `rm [-f]`, references by ID or name; `NAME` column in `ps`
## 3. Verification
- [ ] 3.1 Conformance scenarios (outlives its creator, refuses owner and lease calls, deleted on shutdown) in both runners
- [ ] 3.2 Real CLI tests: `run` then `exec` into the same machine; `stop`, `start`, `rm`; `--rm`
- [ ] 3.3 Docs and release notes
