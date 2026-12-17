# Proposal

## Why

The rig rebuilds its host and runners but reuses guest assets without checking their revision. A stale system-disk agent caused real process scenarios to fail although the current agent implements them.

## What Changes

- Prepare current, portable guest assets automatically before real scenarios, and reuse them only when their inputs match.
- Preserve the configured lab and its system and build disks; prepare isolated derived fixtures that retain their existing guest contents and build tools.
- Refresh the image-workload initramfs and its guest-side helpers as well as the system and build disk agents; sync the prepared assets to selected nodes and report their identity. Reclaim inactive copies in a new, explicitly managed remote cache while preserving active copies and all existing unmarked data.
- Generate the rig's own portable OCI conformance fixture from the current source, without downloads. Do not use or alter a configured OCI archive for these tests.
- Fail before scheduling when a required asset cannot be prepared or verified. Do not silently fall back to a stale guest or modify the fixed workspace verification fixtures.
- Exercise the preparation and failure paths, real execution on both disk roles, remote synchronization, and cleanup. Existing workspace parity remains a separate requirement.

## Capabilities

### New Capabilities

- `rig-guest-preparation`: prepare and verify isolated guest fixtures for a rig run.

### Modified Capabilities

None. This extends the active `add-nestlet-rig` change and must preserve its isolation and node-budget requirements.

## Impact

The rig's real-run preparation, lab input contract, synchronization, tests and documentation change. Preparation needs local guest-build prerequisites and may boot an extra VM; ordinary verification remains unchanged. No production disk, configured lab disk, protocol or SDK API is changed.
