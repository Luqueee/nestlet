## ADDED Requirements

### Requirement: Direct boots on Linux use the firmware of the guest assets
On a Linux host, the QEMU backend SHALL start a direct Linux boot with the verified `qboot.rom` of the guest assets. It SHALL NOT start one with another firmware when that file is missing or changed.

#### Scenario: Image machine
- **WHEN** a Linux host starts an image machine, with an installed QEMU or with the engine of the SDKs
- **THEN** QEMU gets `qboot.rom` from the verified guest assets as its firmware

#### Scenario: System disk machine
- **WHEN** a Linux host starts a machine with a system disk
- **THEN** it boots with the OVMF firmware as before

#### Scenario: Firmware asset changed
- **WHEN** `qboot.rom` is missing or its digest differs from the one the host pins
- **THEN** the host refuses the guest assets as it does for a changed kernel, and no machine starts with another firmware
