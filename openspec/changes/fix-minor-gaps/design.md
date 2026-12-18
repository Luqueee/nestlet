## Cache permissions

Directories were `0555` so a published entry could not be edited. Files stay `0444` (the disk may also be fs-verity sealed, which blocks writes whatever the directory mode), and the entry is published by an atomic no-clobber rename of a fully verified directory, so tampering is still detected by the record and the seal, not by the directory mode. `0700` lets the owner delete the entry. Reuse accepts `0555` so caches made earlier keep working; any other mode is refused as before. The other state directories the host creates (images catalog, system disks, volumes, `.run`, captures) are `0700` already, and read-only files inside writable directories do not block `rm -rf`.

## Image in `ps`

The host knows the reference at `CreateMachine`, so it records it on the machine and returns it in `Machine.image_reference` (a new optional-by-default string; old clients ignore it, old hosts leave it empty). The CLI falls back to the short digest when it is empty (system disks, forks, restores, older hosts). The field is `internal` for the SDKs, so their surface does not change.

## Linger

`loginctl enable-linger` with no user argument acts on the caller; polkit normally allows it for one's own user. A refusal is a missing prerequisite of an explicit request: setup prints it with the manual command and exits nonzero.
