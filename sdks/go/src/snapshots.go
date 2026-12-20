package nestlet

import (
	"context"
	"time"

	"github.com/Luqueee/nestlet/sdks/go/wire"
)

// SnapshotOptions are the optional arguments of an operation; the zero value of a member
// selects its default.
type SnapshotOptions struct {
	TimeoutMs uint32
	// VolumeMode is what the snapshot does with the machine's directory mounts:
	// VolumeCheckpointModeShared keeps referring to the same live directories,
	// VolumeCheckpointModeCopy takes independent copies. Required when the machine has mounts.
	VolumeMode VolumeCheckpointMode
}

// RestoreOptions are the optional arguments of an operation; the zero value of a member
// selects its default.
type RestoreOptions struct {
	Name           string
	StartTimeoutMs uint32
}

// Saves a running machine's disk and memory at one paused instant under a host-scoped name
// and keeps the machine running. Snapshots live for the host session, not beyond it.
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
	req := &wire.CreateSnapshotRequest{
		RequestId:  newRequestID(),
		Source:     sourceID,
		Name:       name,
		TimeoutMs:  options.TimeoutMs,
		VolumeMode: volumeMode,
	}
	if _, err := c.gate(ctx, "snapshot", func(h *HostCapabilities) bool { return h.MemoryCheckpoint }, ""); err != nil {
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

// Saves a running machine's disk and memory at one paused instant under a host-scoped name
// and keeps the machine running. Snapshots live for the host session, not beyond it.
func (m *Machine) Snapshot(ctx context.Context, name string, options *SnapshotOptions) (*Snapshot, error) {
	return m.client.Snapshot(ctx, m, name, options)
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

// Deletes the snapshot. Machines already restored from it keep running.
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

// Starts a new machine from a snapshot's disk and memory. Never falls back to a cold boot.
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
