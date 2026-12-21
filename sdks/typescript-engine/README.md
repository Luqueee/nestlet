# @nestlet/engine-linux-x64

The Nestlet engine for Linux x86-64: `nestletd`, QEMU, firmware and guest assets in one
directory. The `nestlet` package starts the host from here when no `nestletd` is on `PATH`.

This source directory holds only the package manifest (version `0.0.0`). `release:prepare sdk` sets
the real version and the release build fills `bin/`, `firmware/`, `guest/`, `NOTICE` and
`SOURCES.txt`. It is not meant to be used on its own, and it still needs `/dev/kvm` to run machines.
