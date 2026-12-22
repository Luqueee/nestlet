## 1. API and host
- [x] 1.1 Add `ProcessStart.image_default`; resolve it with the code shared with the primary workload
## 2. Clients
- [x] 2.1 CLI sends `image_default`; remove `InspectImage` and `host` use from its machine path
- [x] 2.2 Go and TypeScript `ProcessOptions.imageDefault`; regenerate
## 3. Verification
- [x] 3.1 Conformance scenarios and runner support, README op table
- [x] 3.2 Test that the CLI's machine-facing modules use only the allowed paths
- [x] 3.3 Docs
