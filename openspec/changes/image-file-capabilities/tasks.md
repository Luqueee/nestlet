## 1. Materializer

- [x] 1.1 Read `SCHILY.xattr.security.capability`, validate it and set it after ownership and mode; keep path checks to `path` and `linkpath`
- [x] 1.2 Tests in `crates/nestlet-images/tests/oci.rs`: kept, replaced, hard links, malformed values and other attributes

## 2. Guest

- [x] 2.1 Repin the guest assets for x86_64 and aarch64

## 3. Verify and document

- [x] 3.1 On a Linux host: prepare `docker:dind`, read the attribute in the machine, start `dockerd` and run a container
- [ ] 3.2 On a Mac: prepare an image with a file capability
- [x] 3.3 Update `docs/runtime/README.md`
