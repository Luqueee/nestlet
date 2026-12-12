## 1. Terminal and shell

- [x] 1.1 Propagate only `TERM` on CLI PTY attachments, preserving explicit argv, non-PTY execution and the configured shell. Document the interactive Bash profile for Debian.
- [x] 1.2 Verify terminal fallback, explicit and piped forms, and real PTY command recall with Up in Debian. Exercise resize and Ctrl-C regressions.

## 2. Guest statistics

- [x] 2.1 Review the proposed procfs opt-in and privilege boundary before editing guest code. Implement the host option, guest negotiation, scoped PID namespace, procfs mode, error reporting and cleanup.
- [x] 2.2 Verify default and unary restrictions, namespace isolation and denied remount/write operations, incompatible guest and cleanup. Exercise actual `apt-get update`, `apt-get install htop procps`, `htop` and `top` on Debian KVM. Run the existing verification scripts and strict OpenSpec validation.

## 3. Local installation

- [x] 3.1 With separate authorization and no active VM, update the local binaries and matching guest assets. Set Bash and enable guest statistics in the trusted Debian profile; leave the disk at 512 MiB. Verify arrow-key recall and monitoring tools through the installed service.
