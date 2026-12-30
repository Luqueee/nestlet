## ADDED Requirements

### Requirement: Direct boots on Linux use the firmware of the guest assets
On a Linux host, `nestletd` and the engine of the SDKs SHALL start a direct Linux boot with the `qboot.rom` of the guest assets, checked in the same way and at the same moments as the guest kernel. They SHALL NOT fall back to another firmware.

#### Scenario: Image machine
- **WHEN** a Linux host starts an image machine, with an installed QEMU or with the engine of the SDKs
- **THEN** QEMU gets `qboot.rom` from the guest assets as its firmware

#### Scenario: System disk machine
- **WHEN** a Linux host starts a machine with a system disk
- **THEN** it boots with the OVMF firmware as before

#### Scenario: Firmware asset missing
- **WHEN** an installed host finds no directory with every guest asset, because `qboot.rom` is missing
- **THEN** it refuses to start, naming `nestlet daemon install`

#### Scenario: Firmware asset of an engine changed
- **WHEN** the digest of `qboot.rom` in an engine differs from the pinned one
- **THEN** the engine is refused and no machine starts with another firmware
