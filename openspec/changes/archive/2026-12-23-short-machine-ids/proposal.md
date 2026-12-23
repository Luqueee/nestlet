# Proposal

## Why

Machine IDs are 36-character UUIDs, tedious to type, and they overflow the 20-character `NAME` column of `nestlet ps`, so the table does not line up.

## What Changes

- The host assigns new machines and snapshots 12-character hexadecimal IDs. Creating a machine refuses an ID that the host already holds.
- `nestlet ps` sizes each column to its content on a terminal. Redirected output stays tab-separated.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `host-workspace-api`: format of assigned machine IDs.
- `cli-presentation-completion`: inventory alignment.

## Impact

`crates/nestlet-runtime` (host and CLI). The API already treats IDs as opaque strings. Kept machines keep their existing UUIDs. Request IDs remain UUIDs.
