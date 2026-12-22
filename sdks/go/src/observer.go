package nestlet

import (
	"context"
	"time"

	"github.com/Luqueee/nestlet/sdks/go/wire"
)

// MachineObserver is a read-only view of a machine by ID. It owns nothing: no owner stream, no
// place in the client's list, so closing the client or dropping the observer never changes the
// machine. State and the other accessors are what the host said at OpenMachine or the last Refresh.
type MachineObserver struct{ m *Machine }

// OpenMachine observes the machine with this ID without owning it. An ID no machine has, or one
// the host has already reclaimed, is a NotFound error.
func (c *Client) OpenMachine(ctx context.Context, id string) (*MachineObserver, error) {
	callCtx, cancel := context.WithTimeout(ctx, 5*time.Second)
	defer cancel()
	reply, err := c.wire.GetMachine(callCtx, &wire.GetMachineRequest{MachineId: id})
	if err := failure(ctx, "inspect", err); err != nil {
		return nil, err
	}
	state, err := machineReplyFromWire(reply, id)
	if err != nil {
		return nil, err
	}
	return &MachineObserver{c.handle(state, nil)}, nil
}

// ID is the identity the host gave the machine.
func (o *MachineObserver) ID() string { return o.m.id }

// Name is the name given at start, or "".
func (o *MachineObserver) Name() string { return o.m.name }

// ImageDigest is the digest of the image the machine booted, or "" for a system disk.
func (o *MachineObserver) ImageDigest() string { return o.m.imageDigest }

// State is the state the host reported at the last Refresh.
func (o *MachineObserver) State() MachineState { return o.m.State() }

// Mounts are the effective mounts of a running machine; none once it has stopped.
func (o *MachineObserver) Mounts() []MachineMount { return o.m.Mounts() }

// Network is the latest guest observation of the machine's network, nil without one.
func (o *MachineObserver) Network() *MachineNetwork { return o.m.Network() }

// IP is the confirmed IPv4 address of the guest, or "".
func (o *MachineObserver) IP() string { return o.m.IP() }

// Refresh asks the host again. A machine that is gone is a NotFound error.
func (o *MachineObserver) Refresh(ctx context.Context) error { return o.m.Refresh(ctx) }

// Workload reads the retained primary workload status without owning the machine.
func (o *MachineObserver) Workload(ctx context.Context) (*wire.WorkloadStatus, error) {
	return o.m.Workload(ctx)
}

// Spawn runs a process in the machine, as Machine.Spawn does. It owns nothing: the machine is neither
// kept alive nor released by it, so this is how a client other than the creator's enters a machine.
func (o *MachineObserver) Spawn(ctx context.Context, argv []string, options *ProcessOptions) (*Process, error) {
	return o.m.Spawn(ctx, argv, options)
}
