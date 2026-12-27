# Tasks

## 1. Runtime lifetime

- [ ] 1.1 Give `localMachines` an optional host connector and add `sdks/typescript/test/unit/machines/local.test.mjs` against the fake host: one connection across create, open and remove; a close after the last remove; a refused remove keeps it open; a failed create holds nothing. Verify that the test fails before 1.2
- [ ] 1.2 Add `volumeCreated` and `volumeRemoved` to the lifecycle hooks in `machine/index.ts` and `client/index.ts`, and keep the runtime while `Session` has a volume in `machine/local.ts`. Verify with `cd sdks/typescript && npm run verify`

## 2. Real runtime

- [ ] 2.1 Add a case to `test/conformance/embedded.test.ts` that uses the default operations: create, open, duplicate name, mount, guest write, destroy, open, remove; and a child process that exits with a volume registered. Verify with `npm run test:embedded` on Linux with KVM and record the result in the pull request, because CI does not run it

## 3. Documentation

- [ ] 3.1 In `sdks/typescript/README.md`, say that machines, memory snapshots and registered volumes keep the embedded runtime open, and replace "the directory stays" in the volumes example: only a supplied `path` survives the runtime. Verify with `npm run check:types-examples`

## Workflow follow-up

- After the SDK release, remove the `not-found` warning from the volumes guide in `Luqueee/portfolio` (`content/docs/nestlet/guides/volumes.md`).
- Archive the change and sync `sdk-embedded-runtime`.
