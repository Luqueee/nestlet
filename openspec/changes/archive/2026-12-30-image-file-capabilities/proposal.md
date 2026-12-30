# Proposal

## Why

`docker:dind` cannot be prepared as an image machine. Its layer gives `usr/bin/newuidmap` and `usr/bin/newgidmap` a file capability, recorded as the PAX attribute `SCHILY.xattr.security.capability`. Its value is binary, the materializer checked every PAX value as a path, and preparation failed with `malformed PAX: invalid path value`. With that error corrected, the attribute would still be refused.

## What Changes

- The materializer keeps file capabilities of regular files.
- Every other attribute stays refused, with an error that names it. The path checks apply to `path` and `linkpath` only.

Unchanged: the workspace disk stays `nosuid,nodev`, so the kernel does not grant a stored capability to a program run from that disk. Set-id bits are still stripped.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `oci-workspaces`: the layers' file capabilities are part of the image filesystem.

## Impact

`nestlet-images` and `docs/runtime/README.md`. The preparer is in the initramfs of both guest architectures, so both are repinned; the kernels do not change. The initramfs is part of the prepared image cache key, so images are prepared again. Users get the change with a new host release and a new SDK engine.
