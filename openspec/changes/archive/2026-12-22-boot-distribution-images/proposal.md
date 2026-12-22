# Proposal

## Why

`debian`, `ubuntu`, `fedora`, `mysql`, `amazonlinux` and the full `node` and `python` images do not start. Each fails for one of four reasons: an embedded copy of the config in the manifest, a PAX `mtime` on every file, device nodes under `/dev`, or a 128 MiB disk that must hold the unpacked image and everything the machine writes.

## What Changes

- Ignore a descriptor's embedded `data`. The blob itself is still read and verified.
- Ignore PAX `mtime`, `atime` and `ctime`. File times were never kept.
- Skip device nodes and FIFOs under `dev`, where the guest mounts its own `/dev`. They stay rejected anywhere else.
- Give image machines a 16 GiB sparse disk instead of 128 MiB.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `oci-workspaces`: which image inputs are accepted, and the size of the workspace disk.

## Impact

`nestlet-images`, the guest agent's mount options and the guest assets, so it needs a host release and then an SDK release. Images prepared by an earlier version are prepared again, because the blank disk is part of the cache key. A machine can now fill up to 16 GiB of the host's disk; before, 128 MiB was the bound. In an embedded runtime that data counts against its storage limit.
