# Proposal

## Why

The last two SDK releases (0.5.0 and 0.6.0) published correctly, yet their `sdk-release` run ended red: its last step waits 10 minutes for `proxy.golang.org` to serve `sdks/go@v<version>`, and the proxy answered 404 for about an hour each time while `GOPROXY=direct` resolved the same tag at once. A red run after a correct release hides real failures and invites a rerun that cannot work (the version is already used).

## What Changes

- The final step checks what the workflow owns as a failure: npm serves the version, and the Go module resolves from the tag with `GOPROXY=direct`.
- The public proxy is then polled for the same 10 minutes. If it still does not serve the version, the step ends green with a `::warning::` that names the version and says the proxy may need up to an hour.

## Capabilities

### Modified Capabilities
- `sdk-releases`: the final wait (a new requirement; the release requirement loses its wait clause).

## Impact

`.github/workflows/sdk-release.yml`, `docs/development/README.md`. No change for a release that the proxy serves promptly.
