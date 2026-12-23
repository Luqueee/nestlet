## Why

Starting a machine from a misspelled image fails with "the registry refused access to this image", and the SDK error only says `registry-denied`. `nestlet run` only says "machine failed to start". None of them says that the image may not exist, and the SDK error does not name it. Docker Hub answers the same for a private image and for one that does not exist.

## What Changes

- The host says that the image does not exist or that it has no access to it, and sends the full reference as the `image` metadata of `registry_denied` and `image_not_found_in_registry`.
- `nestlet run` prints that reason.
- The messages of the TypeScript, Go and Python SDKs for those two failures name the image. Their kinds, codes and reasons do not change.
- The text a registry or the host writes is still not passed on by the SDKs, because it could contain a credential. Each SDK writes the sentence from the reference.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `machine-images`: a pull that the registry refuses names the image.

## Impact

`nestlet-runtime` (pull, its status and the CLI), the comments of `errors.proto`, and the error type of the three SDKs. With a host that does not send `image`, the SDK messages stay as they were.
