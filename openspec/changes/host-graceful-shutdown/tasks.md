# Tasks

## 1. Implementation
- [x] 1.1 Handle SIGTERM, SIGINT, SIGHUP in `serve_host`: stop accepting, refuse boots, destroy every machine through the expiry destroy path, cut boots short, bound by `SHUTDOWN_BOUND`, exit 0 or non-zero. Done in `host_grpc.rs` (`serve_host`) and `host_grpc/machines.rs` (`Service::shutdown`, `Inner::enter`).
- [x] 1.2 `nestlet setup` unit: `KillMode=mixed`, `TimeoutStopSec` above the bound. Done in `cli/setup.rs`.

## 2. Verification
- [x] 2.1 Unit tests: shutdown destroys every machine and refuses starts; retries unconfirmed cleanup. Done in `tests/unit/host_grpc_machines.rs`; unit text test in `cli/setup.rs`.
- [x] 2.2 Real QEMU tests: SIGTERM while the image is prepared, during a machine boot and with a running machine leaves no QEMU and exits 0. Done in `tests/host_grpc/real_shutdown.rs`.
