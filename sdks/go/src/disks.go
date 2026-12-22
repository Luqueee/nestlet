package nestlet

import (
	"context"
	"time"

	"github.com/Luqueee/nestlet/sdks/go/wire"
)

// SystemDiskSource identifies a standalone QCOW2 image to import into an embedded runtime.
type SystemDiskSource struct {
	Path string
	ID   string
	Role string
}

// ImportSystemDisk copies a caller-selected system image into this client's embedded runtime.
// Explicit external host connections do not support local imports.
func (c *Client) ImportSystemDisk(ctx context.Context, source SystemDiskSource) (*SystemDisk, error) {
	importer, ok := c.conn.(interface {
		importSystemDisk(context.Context, SystemDiskSource) (*wire.Disk, error)
	})
	if !ok {
		return nil, ErrUnsupportedHost
	}
	for _, field := range []struct{ name, value string }{
		{"path", source.Path}, {"id", source.ID}, {"role", source.Role},
	} {
		if err := checkText(field.name, field.value); err != nil {
			return nil, err
		}
	}
	reply, err := importer.importSystemDisk(ctx, source)
	if err := failure(ctx, "importSystemDisk", err); err != nil {
		return nil, err
	}
	return systemDiskFromWire(reply)
}

// Resolves a system disk generation in the host's store.
func (c *Client) OpenDisk(ctx context.Context, id string) (*SystemDisk, error) {
	if err := checkText("diskId", id); err != nil {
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
