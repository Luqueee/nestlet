# Design

## Context

- `cli/update.rs` and `cli/provenance.rs` are built for Linux only. They use `memfd`, Unix file modes and the name of the Linux archive.
- `guest-assets.yml` signs the macOS and Windows archives of a release as it signs the Linux one (checked on 0.7.4).
- The installers put each version in `versions/<version>` and switch to it with links: two symbolic links on macOS, the `bin` junction on Windows. They check a SHA-256 from the same release, not the signature.
- The host is set to start (launch agent, `Run` entry) with the path of one version. `nestlet daemon install` rewrites it and restarts the host.
- The `sigstore` dependencies compile for `x86_64-pc-windows-gnu`. They have not been compiled for macOS; CI builds it.

## Goals / Non-Goals

**Goals:** the same command, channels and safety rules as on Linux.

**Non-Goals:** branch builds, installations not made by the installers, installing a host that was never set up, changes to the installers.

## Decisions

### 1. The CLI does the placement itself

It does not run the installer script of the release: the installers only compare a checksum published next to the archive, and `update` must replace nothing without a valid signature. It repeats their layout instead, so the installer still works afterwards.

The command refuses, naming the installer, when it was not started through the links (macOS) or from a `versions/<version>/bin` under `%LOCALAPPDATA%\nestlet` (Windows). On macOS it refuses root.

### 2. Verified bytes are the unpacked bytes

The archive is downloaded to a file in a new directory inside `versions`, verified there, and unpacked from that same open file by the system `tar` on its standard input (`/usr/bin/tar`, `%SystemRoot%\System32\tar.exe`). No zip crate, and the sparse disks of the macOS archive stay sparse. `bsdtar` reading the zip from standard input was checked on Windows Server 2025.

### 3. Only releases that have the file of this system

The list of versions filters on `nestlet-<v>-aarch64-macos.tar.gz` or `-x86_64-windows.zip`.

### 4. Order

1. Pick the version, download, verify, unpack.
2. Run the new `nestletd --state-version` and apply the rule of going back.
3. Ask if the host runs.
4. Move the directory to `versions/<v>` (with retries on Windows, for antivirus). A directory already there is moved aside.
5. Switch: on macOS rename a new link over `nestletd` and then over `nestlet`; on Windows change the target of the `bin` junction in place with `FSCTL_SET_REPARSE_POINT`, one call, so there is no moment without `bin`. Checked on Windows Server 2025 with a program running from the old target.
6. Refresh the completion scripts (macOS).
7. If a host is set up, run the new `nestlet daemon install`; if it was stopped, stop it again.
8. Only then remove versions other than the new and the previous one.

The running CLI stays in the previous directory, so Windows never has to replace a program in use.

### 5. A second run finishes

Besides comparing CLI versions, `update` reads the program path of the launch agent or `Run` entry. If it names another version than the CLI, it runs step 7 again.

## Risks / Trade-offs

- A stopped host starts for a moment during `daemon install` before it is stopped again.
- With `NESTLET_CONFIG` set on Windows, `daemon install` refuses: the programs are updated and the command says how to finish.
- A real update can only be tried with two published versions that have the command: two development releases, each asked for first.
- The signature check with the real GitHub service is only exercised by that trial; tests use the unsigned releases of debug builds.
