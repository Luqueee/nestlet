## 1. Real-host suite

- [x] 1.1 Add `packages/client/test/host-real.test.mjs`: spawn `nestlet-host` with placeholder assets in a 0700 temporary directory, borrowed `socketPath`, short lease; cases for unknown image, start failure with confirmed release, host killed mid-lease, abort during acquire, and `close` leaving a borrowed host running. Gate on `NESTLET_HOST_BIN` and `NESTLET_REQUIRE_REAL_HOST`.
- [x] 1.2 Expose the host's failure kind on the lease and refresh the status before failing it (`workspace/lease.ts`, `rpc/channel.ts`, `model.ts`); update the old assertion.

## 2. Wiring

- [x] 2.1 Add a `client-real` pull-request job (toolchain, cache restore, build `nestlet-host`, `npm ci`, run the suite with `NESTLET_REQUIRE_REAL_HOST=1`) and make `scripts/verify.sh` build the host and set the same variables for the client gate; update `docs/development`.
- [ ] 2.2 Run `bash scripts/test-verify.sh`, `bash scripts/verify.sh local`, strict OpenSpec validation and the new job in CI; report anything not run.
