package nestlet

import (
	"context"
	"time"

	"github.com/Luqueee/nestlet/sdks/go/wire"
)

// Creates an empty durable volume. ALREADY_EXISTS for a taken name, RESOURCE_EXHAUSTED when
// the size is above the host's per-volume limit or the total quota.
func (c *Client) CreateVolume(ctx context.Context, name string, sizeBytes uint64) (*Volume, error) {
	if err := checkText("name", name, "", ""); err != nil {
		return nil, err
	}
	req := &wire.CreateVolumeRequest{
		Name:      name,
		SizeBytes: sizeBytes,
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
		volumeName, volumeID = volume.volumeTarget()
	}
	if err := checkReference("name", "Volume", volumeName, ""); err != nil {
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

// Deletes an unmounted volume and its data. FAILED_PRECONDITION "volume in use" while mounted.
func (c *Client) RemoveVolume(ctx context.Context, volume VolumeRef) (*Volume, error) {
	var volumeName, volumeID string
	if volume != nil {
		volumeName, volumeID = volume.volumeTarget()
	}
	if err := checkReference("volume", "Volume", volumeName, ""); err != nil {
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
