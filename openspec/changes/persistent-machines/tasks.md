## 1. Registry

- [x] 1.1 Schema 2 (`machines` table), a `machines` module with create, mark clean, remove, list and reconcile, and the machine lock
- [x] 1.2 Keepable rules in one place; detached keepable machines are created under `<store>/machines/` with linked bases

## 2. Host

- [x] 2.1 Adopt a stopped `Workspace` from a directory, a plan rebuilt from the installed guest assets and the stored request
- [x] 2.2 Keep keepable machines at host stop (graceful power-off, `clean`); destroy the rest as before
- [x] 2.3 Adopt, clean or skip registered machines when the host starts; `start` sets `clean = 0`; delete removes row and directory
- [x] 2.4 The dead-host sweep leaves `<store>/machines/` alone

## 3. Verification

- [x] 3.1 Unit: registry round trip, keepable rules, two-phase failure points, damaged machine, lock ownership
- [x] 3.2 Real QEMU: run, restart the host, `ps`, `start`, `exec` sees the file; SIGKILL of a running and of a stopped machine; cache cleared
- [x] 3.3 Conformance scenario in both SDK runners, with a host restart step
- [ ] 3.4 Rig on both nodes; clean install on the VM with a real `systemctl --user restart`

## 4. Docs

- [x] 4.1 CLI, machines storage table, runtime store layout, the limits above
