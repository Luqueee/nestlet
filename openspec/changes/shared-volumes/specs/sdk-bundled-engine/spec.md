## MODIFIED Requirements

### Requirement: The engine holds everything a host needs
The engine SHALL hold the static `nestlet-host`, `qemu-system-x86_64`, `qemu-img`, `passt`, `virtiofsd`, `mkfs.ext4` and `debugfs` in `bin/`, OVMF firmware in `firmware/`, QEMU option ROMs in `share/qemu/`, versioned guest assets in `guest/`, and `NOTICE` and `SOURCES.txt`. With only the engine and `/dev/kvm`, a host SHALL run image machines and supported directory mounts.

#### Scenario: Empty PATH
- **WHEN** a host started with `--engine` runs with an empty `PATH` and no installed assets, firmware, QEMU or virtiofsd
- **THEN** it starts an image machine and runs a command with a registered directory mounted

#### Scenario: Incomplete engine
- **WHEN** the engine lacks a program or the firmware
- **THEN** the host exits at start with an error naming the missing file and the engine directory, and takes nothing from the system instead
