## Context

The preparation guest runs the materializer as root in the initial user namespace and writes onto the workspace ext4 disk. Both guest kernels have `CONFIG_EXT4_FS_SECURITY`. Nothing between the preparer and a machine copies the files one by one: the cache and snapshots hold whole disks, and `image save` writes the original OCI blobs.

## Goals / Non-Goals

**Goals:** images that use file capabilities are prepared, and the disk carries the attribute.
**Non-Goals:** other extended attributes (`user.*`, ACLs, `security.ima`), and granting capabilities on the workspace disk.

## Decisions

- **Set after ownership and mode, on the installed inode.** A change of owner removes the attribute. A file or link that a later layer puts at the path is another inode, and a whiteout removes the name, so lower capabilities are not carried over.
- **Keep revision 3 with its root id.** The root id is the uid of a user namespace root; the kernel grants such a capability only inside that namespace or its descendants. Nestlet keeps the image's numeric ownership, so the number means the same in the guest, and the preparer writes it as it is. Rejected: converting to revision 2, which would grant the capability everywhere, and refusing it, which grants nothing either way and only fails the image. A root id of `-1` is no uid and the kernel refuses it.
- **A hard link may repeat the capability.** Tar writers may put the record on a link entry too or leave it out. A link without it shares its target's inode; a link with a different value is refused, as different ownership or mode is.
- **Failure to set it fails preparation.** A process without `CAP_SETFCAP`, or a file system without security attributes, gets an error that names the file.
- **The workspace mount stays `nosuid`.** It also disables file capabilities. Container engines inside the machine mount their own file systems from their own images and are not affected.

## Risks / Trade-offs

- A program in the image that relies on a file capability, for example `ping` for a non-root user, still does not get it → documented.
