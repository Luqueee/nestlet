package nestlet

import (
	"context"
	"time"

	"github.com/Luqueee/nestlet/sdks/go/wire"
	"google.golang.org/protobuf/proto"
)

// CreateMachine starts a machine from a generated request. Lease-owned and detached machines open no owner stream.
// A detached machine (OWNERSHIP_MODE_DETACHED) outlives the client: Close does not delete it, only DeleteMachine
// does. When the host stops, an image machine without volumes or a bridge keeps its disks and the next host lists
// it as stopped.
func (c *Client) CreateMachine(ctx context.Context, options *wire.CreateMachineRequest) (*Machine, error) {
	if options == nil {
		return nil, &ConfigError{Field: "machine", Problem: "request is required"}
	}
	req := proto.Clone(options).(*wire.CreateMachineRequest)
	if req.RequestId == "" {
		req.RequestId = newRequestID()
	}
	if req.Snapshot != "" {
		if _, err := c.gate(ctx, "start", func(h *HostCapabilities) bool { return h.DiskSnapshots }, ""); err != nil {
			return nil, err
		}
	}
	reply, err := replayed(ctx, func() (*wire.Machine, error) {
		callCtx, cancel := context.WithTimeout(ctx, 180*time.Second)
		defer cancel()
		result, err := c.wire.CreateMachine(callCtx, req)
		return result, failure(ctx, "start", err)
	})
	if err != nil {
		return nil, err
	}
	state, err := machineReplyFromWire(reply, "")
	if err != nil {
		return nil, err
	}
	return c.adoptMode(state, nil, req.OwnershipMode), nil
}

// StartWorkload starts the primary workload. The request ID is reused if the call is retried.
func (m *Machine) StartWorkload(ctx context.Context, options *wire.StartMachineWorkloadRequest) (*wire.Machine, error) {
	if options == nil {
		return nil, &ConfigError{Field: "workload", Problem: "request is required"}
	}
	req := proto.Clone(options).(*wire.StartMachineWorkloadRequest)
	req.MachineId = m.id
	if req.RequestId == "" {
		req.RequestId = newRequestID()
	}
	return replayed(ctx, func() (*wire.Machine, error) {
		callCtx, cancel := context.WithTimeout(ctx, 180*time.Second)
		defer cancel()
		result, err := m.client.wire.StartMachineWorkload(callCtx, req)
		return result, failure(ctx, "startWorkload", err)
	})
}

// Workload reads the primary workload status from the host.
func (m *Machine) Workload(ctx context.Context) (*wire.WorkloadStatus, error) {
	callCtx, cancel := context.WithTimeout(ctx, 5*time.Second)
	defer cancel()
	reply, err := m.client.wire.GetMachine(callCtx, &wire.GetMachineRequest{MachineId: m.id})
	if err != nil {
		return nil, failure(ctx, "workload", err)
	}
	return reply.GetWorkload(), nil
}

// RenewLease extends the host-enforced lease of a lease-owned machine.
func (m *Machine) RenewLease(ctx context.Context) (*wire.Machine, error) {
	return m.client.RenewMachineLease(ctx, m.id)
}

// RenewMachineLease renews a lease by ID, including one created by another client.
func (c *Client) RenewMachineLease(ctx context.Context, id string) (*wire.Machine, error) {
	callCtx, cancel := context.WithTimeout(ctx, 5*time.Second)
	defer cancel()
	reply, err := c.wire.RenewMachineLease(callCtx, &wire.RenewMachineLeaseRequest{MachineId: id})
	return reply, failure(ctx, "renewLease", err)
}

// DeleteMachine releases a machine by ID, including one created by another client.
func (c *Client) DeleteMachine(ctx context.Context, id string) (*wire.Machine, error) {
	callCtx, cancel := context.WithTimeout(ctx, 60*time.Second)
	defer cancel()
	reply, err := c.wire.DeleteMachine(callCtx, &wire.DeleteMachineRequest{MachineId: id})
	return reply, failure(ctx, "destroy", err)
}
