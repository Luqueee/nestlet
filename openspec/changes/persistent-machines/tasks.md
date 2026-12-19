## 1. Registry

- [ ] 1.1 Schema 2 (`machines` table), a `machines` module with create, mark clean, remove, list and reconcile, and the machine lock
- [ ] 1.2 Keepable rules in one place; detached keepable machines are created under `<store>/machines/` with linked bases

## 2. Host

- [ ] 2.1 Adopt a stopped `Workspace` from a directory, a plan rebuilt from the installed guest assets and the stored request
- [ ] 2.2 Keep keepable machines at host stop (graceful power-off, `clean`); destroy the rest as before
- [ ] 2.3 Adopt, clean or skip registered machines when the host starts; `start` sets `clean = 0`; delete removes row and directory
- [ ] 2.4 The dead-host sweep leaves `<store>/machines/` alone

## 3. Verification

- [ ] 3.1 Unit: registry round trip, keepable rules, two-phase failure points, damaged machine, lock ownership
- [ ] 3.2 Real QEMU: run, restart the host, `ps`, `start`, `exec` sees the file; SIGKILL of a running and of a stopped machine; cache cleared
- [ ] 3.3 Conformance scenario in both SDK runners, with a host restart step
- [ ] 3.4 Rig on both nodes; clean install on the VM with a real `systemctl --user restart`

## 4. Docs

- [ ] 4.1 CLI, machines storage table, runtime store layout, the limits above
