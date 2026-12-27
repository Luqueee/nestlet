## 1. Command

- [x] 1.1 Parse `cp` with `--exclude`, both directions, Windows drive letters and the error cases; add help and unit tests
- [x] 1.2 Copy into a machine: pack locally, unpack with `tar` in the guest
- [x] 1.3 Copy out of a machine with checked extraction; test an archive that tries to leave DEST
- [x] 1.4 Shell completion for `cp` (machine names with `:` and local files) in Bash, Zsh and Fish

## 2. Verify and document

- [x] 2.1 Real host test on Linux: directory in and out, 200 MiB file, exclude, symbolic link, stopped machine
- [x] 2.2 The same trial on the Windows VM and on a Mac
- [x] 2.3 Document `nestlet cp` in `docs/runtime/README.md` and the CLI docs page
