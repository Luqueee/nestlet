package nestlet

import (
	"context"

	"github.com/Luqueee/nestlet/sdks/go/wire"
)

// Sends the build header, then the context entries and file data; the build runs on the host.
func (c *Client) uploadBuild(ctx context.Context, header *wire.BuildHeader, fill func(send func(*wire.BuildImageRequest) error) error) (*BuiltImage, error) {
	callCtx, cancel := context.WithTimeout(ctx, deadlineOf(3600000, header.GetTimeoutMs(), 120000, true))
	defer cancel()
	stream, err := c.wire.BuildImage(callCtx)
	if err != nil {
		return nil, failure(ctx, "buildImage", err)
	}
	reply, err := upload(stream, func(send func(*wire.BuildImageRequest) error) error {
		if err := send(&wire.BuildImageRequest{Part: &wire.BuildImageRequest_Header{Header: header}}); err != nil {
			return err
		}
		return fill(send)
	})
	if err != nil {
		return nil, failure(ctx, "buildImage", err)
	}
	return builtImageFromWire(reply)
}
