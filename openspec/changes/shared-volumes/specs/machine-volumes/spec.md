## REMOVED Requirements

### Requirement: Volume creation
**Reason**: Image-backed volume creation is replaced by host-directory registration in `shared-directory-volumes`.
**Migration**: Existing image data is retained; an incompatible registry is refused for explicit operator resolution.

### Requirement: Volume lookup and removal
**Reason**: Directory registration lookup and removal have different non-destructive semantics.
**Migration**: Use `shared-directory-volumes` lookup and removal.

### Requirement: Exclusive ownership until stop
**Reason**: Directory volumes support concurrent mounts.
**Migration**: Use the per-mount access mode and sharing rules in `shared-directory-volumes`.

### Requirement: Volumes and checkpoints
**Reason**: Checkpoints now support explicit directory sharing or copying.
**Migration**: Use the checkpoint mode in `shared-directory-volumes` and `machine-checkpoints`.

### Requirement: Volume data isolation and cleanup
**Reason**: Host directories are not host-created volume images and their contents must not be deleted on unregister.
**Migration**: Follow directory registration, copy cleanup and data preservation rules in `shared-directory-volumes`.
