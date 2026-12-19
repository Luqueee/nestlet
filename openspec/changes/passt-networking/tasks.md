# Tasks

## 1. Backend
- [x] 1.1 `qemu/passt.rs`: arguments, start and readiness, drop kills; `-netdev stream` in `launch.rs`
- [x] 1.2 `machine.owner` records the passt; the sweep kills it
- [x] 1.3 `QemuBackend::with_passt`; user network offered only with passt

## 2. Host
- [x] 2.1 `nat` defaults to true, `passt` override, `Nat` state and refusal messages
- [x] 2.2 `nestlet setup` lists passt as optional

## 3. Tests
- [x] 3.1 Unit: argv, capability without passt, refusals, config default, sweep of a passt
- [x] 3.2 Real QEMU: outside reachable, loopback not, forward, no passt after destroy or SIGKILL
- [x] 3.3 Rig `network` and `forwarding` scenarios, local and VM

## 4. Docs
- [x] 4.1 Machines and runtime guides, README
