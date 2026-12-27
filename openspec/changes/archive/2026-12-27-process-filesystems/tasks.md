## 1. Guest

- [x] 1.1 Mount procfs without `subset=pid`
- [x] 1.2 Add `/dev/shm`, `/dev/pts`, `ptmx`, `fd`, `stdin`, `stdout`, `stderr`, `full` and `tty`
- [x] 1.3 Update the fixture and host tests that assert the old view
- [x] 1.4 Repin the guest assets for x86_64 and aarch64

## 2. Verify and document

- [x] 2.1 On a Linux host, as root and as a non-root image user: `free`, Node `os.cpus()`, Python `multiprocessing`, `pytest -n auto`, bash `<(...)`, `pty.openpty()`, `df /`, a write under `/proc` fails
- [x] 2.2 The same commands on a Mac
- [x] 2.3 Update `docs/runtime/README.md` and the limits in `skills/nestlet/SKILL.md`
