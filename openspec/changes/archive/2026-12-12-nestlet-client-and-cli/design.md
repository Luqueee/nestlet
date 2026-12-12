## Context

`nestlet.host.v1.Workspaces` currently offers unary Start, Inspect, Renew and Release. Start requires a guest TCP port. The guest process protocol has closed stdin and separate output streams; it cannot attach a shell to a real terminal as-is.

## Goals / Non-Goals

Keep the SDK usable against the existing unary API before the CLI is implemented. Preserve Rust consumers and make interactive sessions local and foreground-only. Do not mount host files or introduce a Docker compatibility layer.

## Decisions

1. **SDK first, owned by Nestlet.** Package a Promise-based TypeScript client with generated bindings from Nestlet's versioned proto and test the packed artifact under Node and Bun. Offer a private launcher and a borrowed Unix-socket connection, explicit cancellation, and a managed workspace lease. No Luqu dependency, per-consumer descriptor or shell invocation. Keep workload readiness with the application consumer.
2. **Shared CLI host, private library hosts.** CLI commands use one owner-only Unix socket from the user's local config. Start the shared host explicitly with the existing launcher; `run` and `ps` use that same host. Do not auto-spawn a new host per command: `ps` would see the wrong inventory. Snapshot the bounded in-memory active records; do not aggregate private sessions or promise history. Use the existing Rust transport/runtime for the native CLI, not a Node dependency.
3. **Additive attachment path.** Add a host bidirectional command stream for foreground execution, separate from unary Start so existing forwarded workloads and wire validation stay intact. The stream identifies one owned workspace even before startup finishes, supports runs with no TCP forward, and carries input, output, resize and confirmed exit separately. Reuse the same host state and lease cleanup rules. The guest protocol explicitly negotiates interactive support; fail on incompatible versions before opening the terminal. Use a PTY for `-t`; without it, keep stdout/stderr separate and only forward stdin with `-i`.
4. **No implicit shell parsing.** Resolve bare `run` from the default local image ID and configured shell argv, then use the same execution path as explicit `-it`. An explicit image with no command uses OCI defaults. Parse options before the image as in Docker; pass the remaining argv unchanged. Reject unsupported modes rather than silently ignoring flags.

## Risks / Trade-offs

- A dropped stream or SIGINT is not proof of guest exit. Restore local terminal mode first, request bounded cleanup with an independent deadline, and preserve the workspace ID when cleanup cannot be confirmed. SIGKILL and host crashes are outside the recovery contract.
- PTY data must not delay resize or cancellation indefinitely. Bound queues and test slow readers and disconnects. Preserve lease expiry and independent cleanup even when output stalls.
- An owned private host alone does not provide global inventory. Document which host `ps` shows, socket permissions, and how to start it.

## Migration Plan

Land and verify the SDK against the existing host first. Add the interactive host/guest path and inventory compatibly, then land the CLI against matching host and guest builds. Luqu can adopt the SDK without waiting for the CLI. Keep publication separate from implementation approval.
