package nestlet

import (
	"context"
	"time"

	"github.com/Luqueee/nestlet/sdks/go/wire"
)

// SnapshotOptions are the optional arguments of an operation; the zero value of a member
// selects its default.
type SnapshotOptions struct {
	// Memory also saves the memory, so that Restore continues the machine where it was. Not
	// available for a machine that runs an image.
	Memory    bool
	TimeoutMs uint32
	// VolumeMode is what a snapshot with memory does with the machine's directory mounts:
	// VolumeCheckpointModeShared keeps referring to the same live directories,
	// VolumeCheckpointModeCopy takes independent copies. Required then when the machine has
	// mounts. A disk snapshot never contains them and takes no mode.
	VolumeMode VolumeCheckpointMode
}

// RestoreOptions are the optional arguments of an operation; the zero value of a member
// selects its default.
type RestoreOptions struct {
	Name           string
	StartTimeoutMs uint32
}

// Saves a running machine's disk under a name and keeps the machine running. The snapshot stays
// until it is removed, and [MachineBuilder.Snapshot] starts machines from it. With
// [SnapshotOptions].Memory it also saves the memory, for Restore, and lives for the host session
// only.
func (c *Client) Snapshot(ctx context.Context, source MachineRef, name string, options *SnapshotOptions) (*Snapshot, error) {
	sourceID, err := machineTarget("source", source)
	if err != nil {
		return nil, err
	}
	if err := checkText("name", name); err != nil {
		return nil, err
	}
	if options == nil {
		options = &SnapshotOptions{}
	}
	volumeMode, err := volumeModeToWire(options.VolumeMode)
	if err != nil {
		return nil, err
	}
	// A host without the capability would ignore the kind and save memory.
	kind, offered := wire.SnapshotKind_SNAPSHOT_KIND_DISK, func(h *HostCapabilities) bool { return h.DiskSnapshots }
	if options.Memory {
		kind, offered = wire.SnapshotKind_SNAPSHOT_KIND_MEMORY, func(h *HostCapabilities) bool { return h.MemoryCheckpoint }
	}
	req := &wire.CreateSnapshotRequest{
		RequestId:  newRequestID(),
		Source:     sourceID,
		Name:       name,
		TimeoutMs:  options.TimeoutMs,
		VolumeMode: volumeMode,
		Kind:       kind,
	}
	if _, err := c.gate(ctx, "snapshot", offered, ""); err != nil {
		return nil, err
	}
	reply, err := replayed(ctx, func() (*wire.Snapshot, error) {
		callCtx, cancel := context.WithTimeout(ctx, deadlineOf(300000, req.GetTimeoutMs(), 30000, false))
		defer cancel()
		reply, err := c.wire.CreateSnapshot(callCtx, req)
		return reply, failure(ctx, "snapshot", err)
	})
	if err != nil {
		return nil, err
	}
	return snapshotFromWire(reply)
}

// Saves a running machine's disk under a name and keeps the machine running. The snapshot stays
// until it is removed, and [MachineBuilder.Snapshot] starts machines from it. With
// [SnapshotOptions].Memory it also saves the memory, for Restore, and lives for the host session
// only.
func (m *Machine) Snapshot(ctx context.Context, name string, options *SnapshotOptions) (*Snapshot, error) {
	return m.client.Snapshot(ctx, m, name, options)
}

// Lists the snapshots of the host, in id order.
func (c *Client) ListSnapshots(ctx context.Context) ([]Snapshot, error) {
	req := &wire.ListSnapshotsRequest{}
	items := make([]Snapshot, 0)
	seen := map[string]struct{}{}
	for {
		callCtx, cancel := context.WithTimeout(ctx, 5000*time.Millisecond)
		reply, err := c.wire.ListSnapshots(callCtx, req)
		cancel()
		if err := failure(ctx, "listSnapshots", err); err != nil {
			return nil, err
		}
		for _, entry := range reply.GetSnapshots() {
			converted, err := snapshotFromWire(entry)
			if err != nil {
				return nil, err
			}
			items = append(items, *converted)
		}
		req.PageToken = reply.GetNextPageToken()
		if req.PageToken == "" {
			return items, nil
		}
		if _, repeated := seen[req.PageToken]; repeated {
			return nil, invalidReply("page token")
		}
		seen[req.PageToken] = struct{}{}
	}
}

// Resolves a snapshot by name, optionally pinned to the id it was issued for.
func (c *Client) OpenSnapshot(ctx context.Context, snapshot SnapshotRef) (*Snapshot, error) {
	var snapshotName, snapshotID string
	if snapshot != nil {
		snapshotName, snapshotID = snapshotTarget(snapshot)
	}
	if err := checkReference("name", "Snapshot", snapshotName); err != nil {
		return nil, err
	}
	req := &wire.GetSnapshotRequest{
		Name: snapshotName,
		Id:   snapshotID,
	}
	callCtx, cancel := context.WithTimeout(ctx, 5000*time.Millisecond)
	defer cancel()
	reply, err := c.wire.GetSnapshot(callCtx, req)
	if err := failure(ctx, "openSnapshot", err); err != nil {
		return nil, err
	}
	return snapshotFromWire(reply)
}

// Deletes the snapshot. Machines already started or restored from it keep running.
func (c *Client) RemoveSnapshot(ctx context.Context, snapshot SnapshotRef) (*Snapshot, error) {
	var snapshotName, snapshotID string
	if snapshot != nil {
		snapshotName, snapshotID = snapshotTarget(snapshot)
	}
	if err := checkReference("snapshot", "Snapshot", snapshotName); err != nil {
		return nil, err
	}
	req := &wire.DeleteSnapshotRequest{
		Name: snapshotName,
		Id:   snapshotID,
	}
	callCtx, cancel := context.WithTimeout(ctx, 5000*time.Millisecond)
	defer cancel()
	reply, err := c.wire.DeleteSnapshot(callCtx, req)
	if err := failure(ctx, "removeSnapshot", err); err != nil {
		return nil, err
	}
	return snapshotFromWire(reply)
}

// Starts a new machine from the disk and memory of a snapshot taken with [SnapshotOptions].Memory.
// Never falls back to a cold boot.
func (c *Client) Restore(ctx context.Context, snapshot SnapshotRef, options *RestoreOptions) (*Machine, error) {
	var snapshotName, snapshotID string
	if snapshot != nil {
		snapshotName, snapshotID = snapshotTarget(snapshot)
	}
	if err := checkReference("snapshot", "Snapshot", snapshotName); err != nil {
		return nil, err
	}
	if options == nil {
		options = &RestoreOptions{}
	}
	req := &wire.RestoreSnapshotRequest{
		RequestId:      newRequestID(),
		Snapshot:       snapshotName,
		Name:           options.Name,
		StartTimeoutMs: options.StartTimeoutMs,
		SnapshotId:     snapshotID,
	}
	if _, err := c.gate(ctx, "restore", func(h *HostCapabilities) bool { return h.MemoryCheckpoint }, ""); err != nil {
		return nil, err
	}
	reply, err := replayed(ctx, func() (*wire.RestoreSnapshotResponse, error) {
		callCtx, cancel := context.WithTimeout(ctx, deadlineOf(360000, req.GetStartTimeoutMs(), 30000, false))
		defer cancel()
		reply, err := c.wire.RestoreSnapshot(callCtx, req)
		return reply, failure(ctx, "restore", err)
	})
	if err != nil {
		return nil, err
	}
	state, err := machineReplyFromWire(reply.GetMachine(), "")
	if err != nil {
		return nil, err
	}
	report, err := restoreReportFromWire(reply)
	if err != nil {
		return nil, err
	}
	return c.adopt(state, report), nil
}
