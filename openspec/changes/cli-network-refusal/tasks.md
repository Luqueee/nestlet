# Tasks

## 1. CLI

- [x] 1.1 Drop the `nat_network` pre-check and the unused `negotiate` call; map a refused `CreateMachine` to the host's message for `INVALID_ARGUMENT` and `FAILED_PRECONDITION`.
- [x] 1.2 Unit test the mapping; update `docs/runtime/README.md`.

## 2. Verification

- [x] 2.1 `cargo test` for the CLI module, `cargo clippy`, and a real run of `nestlet run --network` against a host without passt and one with `"nat": false`.
