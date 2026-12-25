# Tasks

Each group is one pull request. Groups 5 and 6 were to start only after 1.4 and 1.5; on 2026-12-24 the user, who has no Windows computer, asked to go on without 1.4. Tasks marked **[Mac]** need an Apple Silicon Mac, and **[Windows]** a Windows system with a working hypervisor.

## 1. WHPX test

- [x] 1.1 **[Windows]** Boot the released kernel and initramfs with a packaged QEMU and `-accel whpx` in a Windows virtual machine; it passes when the guest's ready message arrives, and records the QEMU version and the boot time of ten runs.
- [x] 1.2 **[Windows]** In the same guest, run a command, write to a disk, open a connection through the network device and take a live disk snapshot through QMP; each prints its own result.
- [x] 1.3 **[Windows]** Try `-cpu host`, Unix sockets for control, QMP and network from a small Rust program, `mke2fs -d` on NTFS, and all of it as a standard user; record each answer.
- [ ] 1.4 **[Windows]** Measure ten boots and the first write of 128 MiB on a Windows 11 computer that is not a virtual machine, and add them to `design.md`. Nobody has taken it: the speed of Windows hosts stays unknown.
- [x] 1.5 Write the results in `design.md`, correct the decisions they change, and ask the user to confirm Windows on QEMU or to review the alternative.

## 2. Workspace on macOS and Windows

- [x] 2.1 Move local streams, owned processes, private files and locks of `nestlet-vmm` into a `sys` module, with no change on Linux; the Linux checks and the real guest tests pass unchanged.
- [x] 2.2 Leave the Linux-only modules out of the other builds and make the workspace compile and pass clippy on macOS aarch64; `cargo test` without guests passes there.
- [x] 2.3 Add the Windows side of `sys`, of the image store and of the paths; the workspace compiles, passes clippy and passes `cargo test` without guests on Windows x86-64, including tests of the access list of a private directory and of a process ended by its job object. The command line, the socket of the host and the `main` of each program stay out of the Windows build until group 5.
- [x] 2.4 Refuse a machine directory whose sockets do not fit the limit of the system (104 bytes on macOS, 108 on Linux and Windows); a test covers one path at the limit and one past it.
- [x] 2.5 Add the macOS and Windows jobs to `verify.yml`; a commit that uses a Unix-only call in a shared module fails the Windows job, and the pull request records the time of both jobs.

## 3. Network helper

- [x] 3.1 Add `helpers/net` on a pinned `gvisor-tap-vsock`, with its configuration on standard input, DNS, loopback forwards, no API, and QEMU and datagram connections; Go tests cover the configuration, a refused `127.0.0.1` and `0.0.0.0`, and exit when standard input closes.
- [x] 3.2 Let the QEMU backend use it instead of `passt` when a test asks for it, with its resolver declared by the backend; real Linux guests pass the existing NAT and forward tests with it.
- [x] 3.3 Test the four attacks of `guest-networking` from a real guest: the host's loopback, the gateway's ports, packets forged to `127.0.0.1` and packets to `0.0.0.0`; each fails with the helper changed to allow it.
- [x] 3.4 Build it for macOS aarch64 and Windows x86-64 in CI, with the license notices of its modules.

## 4. macOS host

- [x] 4.1 Build the ARM64 kernel, initramfs and raw disks in `scripts/guest` with pinned digests; two builds are identical and the guest boots under QEMU's emulation on Linux.
- [x] 4.2 Add the network device to `nestlet-vz-helper` and make it exit when its host is gone; its Swift tests cover the arguments, and CI builds and signs it.
- [x] 4.3 Make the machine service independent of qcow2 and run it on VZ, with firmware required only for system disks; the machine tests pass with the scripted backend on macOS and unchanged on Linux.
- [x] 4.4 Declare what VZ lacks and name macOS in the refusals of volumes, snapshots, forks, system disks, `build`, bridges and `nestlet update`; tests check each message and that nothing was created.
- [x] 4.5 Add the macOS locations and the launch agent to `nestlet daemon`; tests cover the agent's file and each command with a substitute `launchctl`, including a host that fails to start. This includes a default socket without `XDG_RUNTIME_DIR` and ending the processes of every machine at shutdown, which only Linux does today.
- [x] 4.6 Build the macOS archive in the release workflow, with provenance, notices and sources, and teach `install.sh` to install it; tests cover both systems, an Intel Mac, a wrong digest and a release without a macOS archive.
- [ ] 4.7 **[Mac]** Install a development release on a clean account and run every scenario of `macos-host`, the VZ conformance suite and the four attacks of 3.3, including killing the host and restarting the Mac; save the record with the macOS version, the hardware, the boot time and the memory of an idle host. Done in the owner's own session and recorded in `docs/runtime/conformance-evidence.md`; `v0.7.3-dev.1`, installed from its release, ran there too. Not done, by decision of the owner: a clean account and a restart of the Mac stay untested.
- [x] 4.8 **[Mac]** Run a machine from the TypeScript, Go and Python SDKs through the socket, and check the message of each one without it.
- [x] 4.9 Update the README, the runtime guide and the installation pages of the site for macOS, with the tested versions and what is missing; the site's checks pass.

## 5. Windows host

- [x] 5.1 Run QEMU with WHPX and `-cpu host`, with its sockets in a private directory and its processes in a job object; the backend conformance suite passes with real guests. **[Windows]**
- [x] 5.2 Serve the API on a named pipe with the user's access list and connect the CLI to it after checking its owner; tests cover a taken name, a remote client and a pipe of another user.
- [x] 5.3 Run the machine service on Windows, with NAT through `nestlet-net`, kept machines, disk snapshots and `fork`; its real guest tests pass, including removing a machine right after it stops. **[Windows]** The launch tests that use a shell script as QEMU run only on Unix, so this task covers them. It also adds `.exe` to the names of the engine programs, checks who can read a password file, and tests that publishing an image survives an antivirus that holds its files open.
- [x] 5.4 Declare what Windows lacks and name it in the refusals of volumes, memory snapshots, system disks, `build`, bridges and `nestlet update`; tests check each message and that nothing was created.
- [x] 5.5 Support interactive terminals in the CLI, with resize, control keys and restoring the console; tests in a pseudo console cover the shell, Ctrl-C, an error exit and binary output to a file.
- [x] 5.6 Add `nestlet daemon` for Windows: check of the hypervisor, start at sign-in without a window, orderly stop, status and logs; tests cover each command, a disabled feature and a host that fails to start.

## 6. Windows installation and evidence

- [x] 6.1 Build QEMU, `qemu-img` and the patched `mke2fs` for Windows from the pinned sources in the engine container, with notices and sources; the programs start on a clean Windows without desktop and need no DLL besides those of the archive and of Windows.
- [x] 6.2 Build the Windows archive in the release workflow, with provenance, and write `install.ps1`; tests cover a new install, a wrong digest, another architecture and an update while the host runs.
- [x] 6.3 Make the TypeScript SDK accept the Windows endpoint and give the message for a missing one; its unit tests and one real machine pass on Windows with Node 24. **[Windows]**
- [x] 6.4 **[Windows]** Install a development release on a clean account without administrator permission and run every scenario of `windows-host`, `host-socket-access` on Windows and the four attacks of 3.3, including killing the host and restarting Windows; save the record with the edition, the build, the hardware, the boot time and the memory of an idle host. Done on Windows Server 2025 in a virtual machine, with the archive built on the branch and with the release `v0.7.4-dev.1`, and recorded in `docs/runtime/conformance-evidence.md`.
- [x] 6.5 Update the README, the runtime guide and the installation pages of the site for Windows, with the tested builds and what is missing; the site's checks pass.
- [x] 6.6 Run the full Linux checks and the real guest tests once more, and review each specification of this change against the records before archiving it. The Linux checks and the real guest tests passed, and the specifications were reviewed against the records. The review found one scenario without a record, "Restart of the Mac" of `macos-host`: it is untested (see 4.7), and the evidence and the guide say so.
