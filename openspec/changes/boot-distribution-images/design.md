# Design

- **Disk size.** The blank disk is one ext4 file system in a sparse qcow2 file: 16 GiB of capacity takes about 6 MB, 50 KB compressed. A fixed size needs no new option. The guest mounts it with `noinit_itable`, because otherwise the kernel writes the unused inode tables in the background and every overlay grows by about 256 MB.
- **Device nodes.** Skipping only under `dev` keeps the rule that an image cannot place a special file anywhere it would be visible.
- **`data`.** OCI lets a descriptor embed its content. Reading only the blob leaves one source of truth and nothing to compare.
- **Not covered.** Other PAX attributes, among them extended attributes, are still rejected. None of the 17 popular images surveyed has one.
