## 1. Cache removable by its owner

- [x] 1.1 Publish entry directories as `0700`; accept `0555` and `0700` on reuse; keep file modes, verification, no-clobber and atomic publish.
- [x] 1.2 Test: an entry published by the new code is removable by its owner; a legacy `0555` entry still verifies.

## 2. `nestlet ps` image

- [x] 2.1 Add `Machine.image_reference`, record it at `CreateMachine`, regenerate the SDK code.
- [x] 2.2 IMAGE column shows the reference, else the short digest; test the formatting.

## 3. `nestlet setup --linger`

- [x] 3.1 Implement the flag, the error report and the unchanged hint without it.
- [x] 3.2 Tests with a stub `loginctl` on `PATH`; README and `docs/runtime` mention the flag.
