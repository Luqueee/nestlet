# Design

- **What the workflow owns.** The tag is created by the workflow, so `GOPROXY=direct` resolving it proves the tag, the module path and `go.mod` are right. The proxy's cache is outside the workflow's control, so a negative answer from it is a warning, not a failure.
- **Same 10 minutes.** The proxy poll keeps its bound; waiting longer would keep a runner busy for an external cache.
- **No retry of the release.** The version is already used, so a rerun of a red run could only fail at the version check.

## Risks

- A proxy that never serves the version goes unnoticed unless someone reads the warning. The summary line names the exact `go list` command to run later.
