## MODIFIED Requirements

### Requirement: One-command setup
`nestlet setup` SHALL, without root, check `/dev/kvm` access, find OVMF firmware, download the guest assets (kernel, initramfs, boot image, blank disk) for its own version into the standard location, install and enable the user units, and report what is missing. It SHALL be safe to rerun and the only place that downloads assets. Each file SHALL match the SHA-256 compiled into the binary before it is moved into place.

#### Scenario: Fresh user
- **WHEN** a user without any Nestlet files runs `nestlet setup` on a host with `/dev/kvm`, QEMU and OVMF installed
- **THEN** the assets and units are installed, the socket unit is active and `nestlet run -it alpine /bin/sh` works with no other step

#### Scenario: Digest mismatch
- **WHEN** a downloaded file does not match its pinned SHA-256
- **THEN** setup installs nothing, removes its temporary files, leaves a previous installation unchanged and exits nonzero naming the file

#### Scenario: Repeated setup
- **WHEN** setup runs on a host where it already completed
- **THEN** verified assets are not downloaded again, the units are brought to the current definition and the command succeeds

#### Scenario: Missing prerequisite
- **WHEN** `/dev/kvm` is not accessible, OVMF is not found or QEMU is not on `PATH`
- **THEN** setup names each missing prerequisite and the usual remedy, and does not claim success

#### Scenario: Lingering
- **WHEN** the user's systemd instance would stop at logout
- **THEN** setup says so and names `nestlet setup --linger` and `loginctl enable-linger`; without the flag it does not run it

#### Scenario: Linger requested
- **WHEN** setup runs with `--linger`
- **THEN** it runs `loginctl enable-linger` and reports linger as enabled, or, if the system refuses, reports the error and the manual command and exits nonzero
