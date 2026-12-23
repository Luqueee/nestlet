package nestlet

import (
	"context"
	"time"

	"github.com/Luqueee/nestlet/sdks/go/src/model"
	"github.com/Luqueee/nestlet/sdks/go/src/plan"
	"github.com/Luqueee/nestlet/sdks/go/wire"
)

type MachineBuilder struct {
	client           *Client
	name             string
	system           string
	cpus             *uint32
	memoryMiB        *uint32
	network          *NetworkPlan
	mounts           []mountSpec
	image            ImageRef
	snapshot         string
	snapshotID       string
	networkTimeoutMs uint32
	forward          uint32
	err              error
}

type mountSpec struct {
	volume   string
	volumeID string
	path     string
	options  MountOptions
}

// Boots a machine from a sealed disk, an image or a disk snapshot on a fresh private overlay. A repeated request_id with
// identical input returns the original machine; with different input, ALREADY_EXISTS.
func (c *Client) Builder(name string) *MachineBuilder {
	return &MachineBuilder{client: c, name: name}
}

// fail keeps the first error of a setter; Start reports it.
func (b *MachineBuilder) fail(err error) *MachineBuilder {
	if b.err == nil {
		b.err = err
	}
	return b
}

func (b *MachineBuilder) System(disk SystemDiskRef) *MachineBuilder {
	var id string
	if disk != nil {
		id = model.SystemDiskID(disk)
	}
	if id == "" {
		return b.fail(&ConfigError{Field: "system", Problem: "must be a SystemDisk or its id"})
	}
	b.system = id
	return b
}

func (b *MachineBuilder) Cpus(cpus uint32) *MachineBuilder {
	b.cpus = &cpus
	return b
}

func (b *MachineBuilder) MemoryMiB(memoryMiB uint32) *MachineBuilder {
	b.memoryMiB = &memoryMiB
	return b
}

// Memory is like MemoryMiB but as a size in bytes, rounded up to whole MiB.
func (b *MachineBuilder) Memory(size uint64) *MachineBuilder {
	mib, err := mebibytes("memory", size)
	if err != nil {
		return b.fail(err)
	}
	b.memoryMiB = &mib
	return b
}

func (b *MachineBuilder) Network(plan NetworkPlan) *MachineBuilder {
	checked, err := checkedPlan(plan)
	if err != nil {
		return b.fail(err)
	}
	b.network = &checked
	return b
}

// Mount mounts a directory volume at a guest path; any number of machines can mount one volume at
// once. A nil options is a read-write mount owned by 0:0 in the guest. The host validates the
// path, overlaps and access.
func (b *MachineBuilder) Mount(volume VolumeRef, path string, options *MountOptions) *MachineBuilder {
	mounts, err := addMount(b.mounts, volume, path, options)
	if err != nil {
		return b.fail(err)
	}
	b.mounts = mounts
	return b
}

func (b *MachineBuilder) Image(image ImageRef) *MachineBuilder {
	if _, _, err := imageParts("image", image); err != nil {
		return b.fail(err)
	}
	b.image = image
	return b
}

// Snapshot boots from a snapshot taken without memory. The machine has a disk of its own, and
// removing the snapshot leaves it running. Without Cpus or Memory it gets those of the machine the
// snapshot was taken of.
func (b *MachineBuilder) Snapshot(snapshot SnapshotRef) *MachineBuilder {
	var name, id string
	if snapshot != nil {
		name, id = snapshotTarget(snapshot)
	}
	if err := checkReference("snapshot", "Snapshot", name); err != nil {
		return b.fail(err)
	}
	b.snapshot, b.snapshotID = name, id
	return b
}

func (b *MachineBuilder) NetworkTimeoutMs(networkTimeoutMs uint32) *MachineBuilder {
	b.networkTimeoutMs = networkTimeoutMs
	return b
}

func (b *MachineBuilder) Forward(forward uint32) *MachineBuilder {
	b.forward = forward
	return b
}

type (
	// SystemDiskRef names a system disk: a *SystemDisk, or a DiskID.
	SystemDiskRef = model.SystemDiskRef
	// DiskID is a system disk referred to by its id.
	DiskID = model.DiskID
)

// addMount adds one more mount to those already given; the host validates paths and overlaps.
func addMount(existing []mountSpec, volume VolumeRef, path string, options *MountOptions) ([]mountSpec, error) {
	var name, id string
	if volume != nil {
		name, id = volumeTarget(volume)
	}
	if err := checkReference("mount", "Volume", name); err != nil {
		return nil, err
	}
	spec := mountSpec{volume: name, volumeID: id, path: path}
	if options != nil {
		spec.options = *options
	}
	return append(existing[:len(existing):len(existing)], spec), nil
}

// Start retries once after a lost connection; the host replays the original machine.
func (b *MachineBuilder) Start(ctx context.Context) (*Machine, error) {
	if b.err != nil {
		return nil, b.err
	}
	network, nat := plan.Attachment(b.network)
	mounts := make([]*wire.Mount, 0, len(b.mounts))
	for _, mount := range b.mounts {
		readOnly := mount.options.ReadOnly
		wired := &wire.Mount{Volume: mount.volume, VolumeId: mount.volumeID, Path: mount.path, ReadOnly: &readOnly}
		if mount.options.GuestUID != 0 {
			wired.GuestUid = &mount.options.GuestUID
		}
		if mount.options.GuestGID != 0 {
			wired.GuestGid = &mount.options.GuestGID
		}
		mounts = append(mounts, wired)
	}
	req := &wire.CreateMachineRequest{
		RequestId:        newRequestID(),
		Name:             b.name,
		Cpus:             b.cpus,
		MemoryMib:        b.memoryMiB,
		Network:          network,
		Nat:              nat,
		Mounts:           mounts,
		NetworkTimeoutMs: b.networkTimeoutMs,
		GuestTcpPort:     b.forward,
		Snapshot:         b.snapshot,
		SnapshotId:       b.snapshotID,
	}
	req.DiskId = b.system
	if _, err := b.client.gate(ctx, "start", func(h *HostCapabilities) bool { return h.SystemDisks }, ""); err != nil {
		return nil, err
	}
	if b.snapshot != "" {
		if _, err := b.client.gate(ctx, "start", func(h *HostCapabilities) bool { return h.DiskSnapshots }, ""); err != nil {
			return nil, err
		}
	}
	if b.image == nil {
		return b.send(ctx, req)
	}
	imageHost, imageReference, err := imageParts("image", b.image)
	if err != nil {
		return nil, err
	}
	if _, err := b.client.gate(ctx, "start", func(h *HostCapabilities) bool { return h.Images }, ""); err != nil {
		return nil, err
	}
	req.Image = &wire.ImageRef{HostId: imageHost, Reference: imageReference}
	return b.send(ctx, req)
}

func (b *MachineBuilder) send(ctx context.Context, req *wire.CreateMachineRequest) (*Machine, error) {
	c := b.client
	reply, err := replayed(ctx, func() (*wire.Machine, error) {
		callCtx, cancel := context.WithTimeout(ctx, 180000*time.Millisecond)
		defer cancel()
		reply, err := c.wire.CreateMachine(callCtx, req)
		return reply, failure(ctx, "start", err)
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
