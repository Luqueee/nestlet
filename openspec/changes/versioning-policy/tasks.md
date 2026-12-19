# Tasks

## 1. Policy
- [x] 1.1 "Versioning" section and compatibility table; README link
- [x] 1.2 Compatibility evidence: both SDKs' fake conformance against published host binaries v0.2.0 and v0.2.3

## 2. SDK API check
- [x] 2.1 `release:check-sdk` (Go and TypeScript against the last SDK release), tests
- [x] 2.2 Called by `release:prepare sdk` and the `sdk-release` workflow

## 3. Provenance
- [x] 3.1 `actions/attest-build-provenance` in the release job of `guest-assets.yml`
- [ ] 3.2 Next host release: `gh attestation verify` on its tarball
