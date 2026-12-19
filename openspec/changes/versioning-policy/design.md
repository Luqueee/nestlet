# Design

## Decisions

- **Two lines, documented rather than merged.** The API between host and SDK is versioned by its package (`nestlet.machines.v1`); a single version would release the SDKs for every host fix. The compatibility table is evidence, not a promise: both SDKs' fake-host conformance run against the published `nestlet-host` binaries of v0.2.0 and v0.2.3 (29 passed each), and `api/` has not changed since SDK 0.4.0.
- **The API check gates the release, not every pull request.** The version is decided when a release is prepared, so the check runs in `release:prepare sdk` and the `sdk-release` workflow against the last `sdks/go/v*` tag. Go uses the Go team's tooling; TypeScript compares the exported declarations of the published package with the working tree, conservatively (a removed or changed export is incompatible).
- **Attest before uploading.** The attestation step runs in the release job before the upload, so a failure publishes nothing. Subjects: the four guest assets, the tarball and `install.sh` (the `.sha256` files and `SHA256SUMS` are covered by the files they name). `install.sh` keeps verifying SHA-256 only: requiring `gh` would break the one-line install.

## Risks

- The TypeScript comparison flags any changed declaration text, including compatible widenings; the cost is an unnecessary minor bump.
- The first attested release is the next host release; the attestation step has not run yet.
