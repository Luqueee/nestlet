## 1. TypeScript client library

- [x] 1.1 Review the proposed public client and package boundary, then implement generated unary bindings, private and borrowed host modes and managed leases. Test startup ownership, overlapping workspaces, cancellation, renewal, lost observation, and independent cleanup after a lost Start reply or release failure.
- [x] 1.2 Document asset and host compatibility; pack and install the library in clean Node and Bun consumers. Verify lifecycle against the existing host with real QEMU/KVM, including independent release and no launch on import. Record the library artifact and matching host version for Luqu.

The approved `@nestlet/client` 0.1.0 package lives in `packages/client/`. The final locally packed `nestlet-client-0.1.0.tgz` (SHA-256 `cab3e2b6390446e536358bec97a4db7049802e3cf0423a7778a5a0ecb59b222d`) works with the unchanged host at `c27f08e`. It was not published. The NodeNext declaration checker verifies that Effect and generated wire types remain private.

The final 18 SDK tests, Oxfmt, type-aware Oxlint, the SDK architecture checker, `bash scripts/test-verify.sh` and `bash scripts/verify.sh local` passed. The installed package passed the real dual-workspace smoke independently under Node 24.21.0 and Bun 1.4.2 on Linux x86-64, QEMU 11.1.4 and KVM. Import and an unused client created no infrastructure. The test outlived the original lease, released one host without interrupting the other, then confirmed both endpoints and private launcher directories were gone. Borrowed transport was tested locally over Unix gRPC; abrupt host death and platforms beyond this fixture were not verified.

## 2. Host and guest foreground execution

- [x] 2.1 Agree the additive host wire and guest negotiation changes. Implement bounded guest PTY/input/output and resize support with regression checks for captured output and old negotiation.
- [x] 2.2 Implement host attachment and inventory on the owner-only Unix socket. Verify no TCP forward is needed, `List` only returns active records without sensitive inputs, multiple clients see the same host state, and disconnect cleans up without breaking unary clients. Exercise real KVM attachment, sustained slow-reader behavior and cancellation.

**Evidence:** The local gate and opt-in Bun Unix-socket transport smoke passed. Both real `host_grpc` smokes passed on Linux x86-64 with QEMU 11.1.4/KVM: the rebuilt guest accepted PTY input, resize and Ctrl-C, reported its confirmed exit, and supported non-PTY stdin/EOF and separate stdout/stderr. A separate client saw active workspaces with no forwarded endpoint; the host cleaned up after an output-flooding workspace lost its client after four seconds without reading. The prior pinned guest still served the legacy HTTP lease workflow. The unchanged Phase 1 SDK tarball also passed its real lease smoke against the new host under Node and Bun. CLI terminal restoration and user-facing commands belong to Phase 3.

## 3. Native CLI

- [x] 3.1 Implement and document `nestlet run`, the Docker-style argv form and `-i`/`-t`. Test configured defaults, OCI command defaults, explicit command argv, exit status, PTY restoration, resize and Ctrl-C against a real guest.
- [x] 3.2 Implement and document `nestlet ps` and `nestlet list`. In a two-terminal PTY smoke, verify a running default shell is visible, exits and disappears; verify idle and unreachable hosts separately. Run the Nestlet repository verification command and strict OpenSpec checks; record platform and remaining recovery limits.

**Evidence:** The native CLI opened a static BusyBox shell by default on Linux x86-64 with QEMU 11.1.4/KVM. A second local terminal saw the workspace with `ps`; `list` became empty after exit. The smoke verified initial and changed terminal sizes, Ctrl-C delivery to the guest foreground command, guest exit status and local terminal restoration on exit and SIGTERM. Explicit pipe input and EOF, OCI command defaults, `-t` without attached stdin, `-it` rejecting nonterminal stdin, and an unavailable host were exercised. `bash scripts/test-verify.sh`, `bash scripts/verify.sh local` and all three real `host_grpc` KVM smokes passed. SIGKILL, host-crash recovery and other platforms were not verified.

## Workflow follow-up

- Review before sync/archive. Publish only by separate authorization. Luqu adopts the versioned library after Phase 1, independently of CLI availability.
