package nestlet

import (
	"context"
	"time"

	"github.com/Luqueee/nestlet/sdks/go/wire"
)

// VolumeOptions are the optional arguments of CreateVolume; the zero value of a member
// selects its default.
type VolumeOptions struct {
	// Path is an absolute directory on the host, which the host checks against the caller's own
	// access. Empty creates a managed directory, whose path the returned Volume reports.
	Path string
}

// MountOptions say how a volume is mounted; the zero value is a read-write mount whose files
// the guest sees owned by 0:0.
type MountOptions struct {
	// ReadOnly mounts the volume read-only.
	ReadOnly bool
	// GuestUID and GuestGID are the owner and group the guest sees on the mounted files.
	GuestUID uint32
	GuestGID uint32
}

// volumeModeToWire is the host's value of a snapshot or fork volume mode; empty is unspecified,
// which the host rejects when the machine has directory mounts.
func volumeModeToWire(mode VolumeCheckpointMode) (wire.VolumeCheckpointMode, error) {
	switch mode {
	case "":
		return wire.VolumeCheckpointMode_VOLUME_CHECKPOINT_MODE_UNSPECIFIED, nil
	case VolumeCheckpointModeShared:
		return wire.VolumeCheckpointMode_VOLUME_CHECKPOINT_MODE_SHARED, nil
	case VolumeCheckpointModeCopy:
		return wire.VolumeCheckpointMode_VOLUME_CHECKPOINT_MODE_COPY, nil
	}
	return 0, &ConfigError{Field: "volumeMode", Problem: "must be shared or copy"}
}

// Registers a host directory under name, or creates a managed one when options.Path is empty;
// the returned Volume reports the directory's path. ALREADY_EXISTS for a taken name; the host
// rejects paths the caller cannot access.
func (c *Client) CreateVolume(ctx context.Context, name string, options *VolumeOptions) (*Volume, error) {
	if err := checkText("name", name); err != nil {
		return nil, err
	}
	req := &wire.CreateVolumeRequest{Name: name}
	if options != nil && options.Path != "" {
		req.Path = &options.Path
	}
	if _, err := c.gate(ctx, "createVolume", func(h *HostCapabilities) bool { return h.Volumes }, ""); err != nil {
		return nil, err
	}
	callCtx, cancel := context.WithTimeout(ctx, 60000*time.Millisecond)
	defer cancel()
	reply, err := c.wire.CreateVolume(callCtx, req)
	if err := failure(ctx, "createVolume", err); err != nil {
		return nil, err
	}
	return volumeFromWire(reply)
}

// Resolves a volume by name, optionally pinned to the id it was issued for.
func (c *Client) OpenVolume(ctx context.Context, volume VolumeRef) (*Volume, error) {
	var volumeName, volumeID string
	if volume != nil {
		volumeName, volumeID = volumeTarget(volume)
	}
	if err := checkReference("name", "Volume", volumeName); err != nil {
		return nil, err
	}
	req := &wire.GetVolumeRequest{
		Name: volumeName,
		Id:   volumeID,
	}
	if _, err := c.gate(ctx, "openVolume", func(h *HostCapabilities) bool { return h.Volumes }, ""); err != nil {
		return nil, err
	}
	callCtx, cancel := context.WithTimeout(ctx, 5000*time.Millisecond)
	defer cancel()
	reply, err := c.wire.GetVolume(callCtx, req)
	if err := failure(ctx, "openVolume", err); err != nil {
		return nil, err
	}
	return volumeFromWire(reply)
}

// Removes the registration; the directory and its contents are never deleted. FAILED_PRECONDITION
// "volume in use" while mounted.
func (c *Client) RemoveVolume(ctx context.Context, volume VolumeRef) (*Volume, error) {
	var volumeName, volumeID string
	if volume != nil {
		volumeName, volumeID = volumeTarget(volume)
	}
	if err := checkReference("volume", "Volume", volumeName); err != nil {
		return nil, err
	}
	req := &wire.DeleteVolumeRequest{
		Name: volumeName,
		Id:   volumeID,
	}
	if _, err := c.gate(ctx, "removeVolume", func(h *HostCapabilities) bool { return h.Volumes }, ""); err != nil {
		return nil, err
	}
	callCtx, cancel := context.WithTimeout(ctx, 60000*time.Millisecond)
	defer cancel()
	reply, err := c.wire.DeleteVolume(callCtx, req)
	if err := failure(ctx, "removeVolume", err); err != nil {
		return nil, err
	}
	return volumeFromWire(reply)
}
