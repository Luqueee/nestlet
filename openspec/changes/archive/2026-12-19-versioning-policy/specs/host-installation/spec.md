## ADDED Requirements

### Requirement: Release files carry build provenance
The release job SHALL record signed SLSA build provenance for the four guest assets, the binaries tarball and `install.sh` before uploading them, so that `gh attestation verify FILE --repo Luqueee/nestlet` succeeds for each published file.

#### Scenario: Verifying a downloaded tarball
- **WHEN** a user runs `gh attestation verify` on a tarball downloaded from a release made after this change
- **THEN** it reports provenance from the `guest-assets` workflow at that release's tag

#### Scenario: Attestation fails
- **WHEN** recording the provenance fails
- **THEN** the release job stops before uploading any file
