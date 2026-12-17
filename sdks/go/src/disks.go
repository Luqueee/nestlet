package nestlet

import (
	"context"
	"time"

	"github.com/Luqueee/nestlet/sdks/go/wire"
)

// Resolves a system disk generation in the host's store.
func (c *Client) OpenDisk(ctx context.Context, id string) (*SystemDisk, error) {
	if err := checkText("diskId", id, "", ""); err != nil {
		return nil, err
	}
	req := &wire.GetDiskRequest{
		DiskId: id,
	}
	if _, err := c.gate(ctx, "openDisk", func(h *HostCapabilities) bool { return h.SystemDisks }, ""); err != nil {
		return nil, err
	}
	callCtx, cancel := context.WithTimeout(ctx, 120000*time.Millisecond)
	defer cancel()
	reply, err := c.wire.GetDisk(callCtx, req)
	if err := failure(ctx, "openDisk", err); err != nil {
		return nil, err
	}
	return systemDiskFromWire(reply)
}
