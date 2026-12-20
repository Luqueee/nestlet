package nestlet

import (
	"context"
	"time"

	"github.com/Luqueee/nestlet/sdks/go/src/plan"
	"github.com/Luqueee/nestlet/sdks/go/wire"
)

// ForkOptions are the optional arguments of an operation; the zero value of a member
// selects its default.
type ForkOptions struct {
	Name      string
	Cpus      uint32
	MemoryMiB uint32
	// Memory is like MemoryMiB but as a size in bytes, rounded up to whole MiB; not
	// combinable with it.
	Memory  uint64
	Network *NetworkPlan
	// VolumeMode is what the child does with the source's directory mounts:
	// VolumeCheckpointModeShared mounts the same live directories, VolumeCheckpointModeCopy gives
	// it independent copies. Required when the source has mounts.
	VolumeMode VolumeCheckpointMode
}

// Reports what this host can do. Must be called before CreateMachine.
func (c *Client) Negotiate(ctx context.Context) (*HostCapabilities, error) {
	return c.negotiated.get(func() (*HostCapabilities, error) {
		callCtx, cancel := context.WithTimeout(ctx, 5000*time.Millisecond)
		defer cancel()
		reply, err := c.wire.NegotiateCapabilities(callCtx, &wire.NegotiateCapabilitiesRequest{})
		if err := failure(ctx, "negotiate", err); err != nil {
			return nil, err
		}
		return hostCapabilitiesFromWire(reply)
	})
}

// Lists the machines of the host, in machine_id order, one page at a time.
func (c *Client) ListMachines(ctx context.Context) ([]MachineReply, error) {
	req := &wire.ListMachinesRequest{}
	items := make([]MachineReply, 0)
	seen := map[string]struct{}{}
	for {
		callCtx, cancel := context.WithTimeout(ctx, 5000*time.Millisecond)
		reply, err := c.wire.ListMachines(callCtx, req)
		cancel()
		if err := failure(ctx, "listMachines", err); err != nil {
			return nil, err
		}
		for _, entry := range reply.GetMachines() {
			converted, err := machineReplyFromWire(entry, "")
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

// Cold boots a new machine from a consistent view of a running machine's disk. Never copies
// RAM or processes, never publishes a disk or snapshot, and leaves the source running.
// Replay rules are those of CreateMachine.
func (c *Client) Fork(ctx context.Context, source MachineRef, options *ForkOptions) (*Machine, error) {
	sourceID, err := machineTarget("source", source)
	if err != nil {
		return nil, err
	}
	if options == nil {
		options = &ForkOptions{}
	}
	memoryMiBValue := options.MemoryMiB
	if options.Memory != 0 {
		if options.MemoryMiB != 0 {
			return nil, &ConfigError{Field: "memory", Problem: "cannot be combined with memoryMiB"}
		}
		mib, err := mebibytes("memory", options.Memory)
		if err != nil {
			return nil, err
		}
		memoryMiBValue = mib
	}
	var planValue *NetworkPlan
	if options.Network != nil {
		checked, err := checkedPlan(*options.Network)
		if err != nil {
			return nil, err
		}
		planValue = &checked
	}
	network, nat := plan.Attachment(planValue)
	volumeMode, err := volumeModeToWire(options.VolumeMode)
	if err != nil {
		return nil, err
	}
	req := &wire.ForkMachineRequest{
		RequestId:  newRequestID(),
		Source:     sourceID,
		Name:       options.Name,
		Cpus:       options.Cpus,
		MemoryMib:  memoryMiBValue,
		Network:    network,
		Nat:        nat,
		VolumeMode: volumeMode,
	}
	if _, err := c.gate(ctx, "fork", func(h *HostCapabilities) bool { return h.LiveDiskCapture }, ""); err != nil {
		return nil, err
	}
	reply, err := replayed(ctx, func() (*wire.Machine, error) {
		callCtx, cancel := context.WithTimeout(ctx, 400000*time.Millisecond)
		defer cancel()
		reply, err := c.wire.ForkMachine(callCtx, req)
		return reply, failure(ctx, "fork", err)
	})
	if err != nil {
		return nil, err
	}
	state, err := machineReplyFromWire(reply, "")
	if err != nil {
		return nil, err
	}
	return c.adopt(state, nil), nil
}

// Cold boots a new machine from a consistent view of a running machine's disk. Never copies
// RAM or processes, never publishes a disk or snapshot, and leaves the source running.
// Replay rules are those of CreateMachine.
func (m *Machine) Fork(ctx context.Context, options *ForkOptions) (*Machine, error) {
	return m.client.Fork(ctx, m, options)
}

// Publishes the filesystem of a running image machine as a new local image: one layer over
// the image the machine booted, holding what it added, changed and deleted, taken from one
// crash-consistent view of its disk (the guest is told to sync and its CPUs pause while the
// disk file is copied). The machine keeps running and its state is unchanged. Nothing is
// tagged unless the whole commit succeeds. The layer is computed in the isolated build VM.
// FAILED_PRECONDITION "unsupported capability: commit ..." when the host has no build VM;
// FAILED_PRECONDITION when the machine is not running or does not run an image (a system
// disk machine is sealed, not committed); INVALID_ARGUMENT for a bad tag; NOT_FOUND for an
// unknown machine; ABORTED when the layer computation fails; DEADLINE_EXCEEDED on timeout;
// RESOURCE_EXHAUSTED when storage runs out.
func (c *Client) CommitMachine(ctx context.Context, machine MachineRef, tag string) (*Image, error) {
	machineID, err := machineTarget("source", machine)
	if err != nil {
		return nil, err
	}
	if err := checkText("tag", tag); err != nil {
		return nil, err
	}
	req := &wire.PublishMachineImageRequest{
		MachineId: machineID,
		Tag:       tag,
	}
	if _, err := c.gate(ctx, "commitMachine", func(h *HostCapabilities) bool { return h.Commit }, KindUnsupportedCapability); err != nil {
		return nil, err
	}
	callCtx, cancel := context.WithTimeout(ctx, 600000*time.Millisecond)
	defer cancel()
	reply, err := c.wire.PublishMachineImage(callCtx, req)
	if err := failure(ctx, "commitMachine", err); err != nil {
		return nil, err
	}
	return imageFromWire(reply)
}

// Publishes the filesystem of a running image machine as a new local image: one layer over
// the image the machine booted, holding what it added, changed and deleted, taken from one
// crash-consistent view of its disk (the guest is told to sync and its CPUs pause while the
// disk file is copied). The machine keeps running and its state is unchanged. Nothing is
// tagged unless the whole commit succeeds. The layer is computed in the isolated build VM.
// FAILED_PRECONDITION "unsupported capability: commit ..." when the host has no build VM;
// FAILED_PRECONDITION when the machine is not running or does not run an image (a system
// disk machine is sealed, not committed); INVALID_ARGUMENT for a bad tag; NOT_FOUND for an
// unknown machine; ABORTED when the layer computation fails; DEADLINE_EXCEEDED on timeout;
// RESOURCE_EXHAUSTED when storage runs out.
func (m *Machine) Commit(ctx context.Context, tag string) (*Image, error) {
	return m.client.CommitMachine(ctx, m, tag)
}
