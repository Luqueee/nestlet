package nestlet

import (
	"context"
	"errors"
	"io"
	"os"
	"regexp"
	"time"

	"github.com/Luqueee/nestlet/sdks/go/wire"
	"google.golang.org/grpc/codes"
)

// LoadImageOptions are the optional arguments of an operation; the zero value of a member
// selects its default.
type LoadImageOptions struct {
	Tag string
}

// PullImageOptions are the optional arguments of an operation; the zero value of a member
// selects its default.
type PullImageOptions struct {
	Platform string
}

// Streams the OCI layout tar at `path` into the host's catalog, where it is verified. Needs `negotiate().images`; not retried after a lost connection.
func (c *Client) LoadImage(ctx context.Context, path string, options *LoadImageOptions) (*Image, error) {
	if options == nil {
		options = &LoadImageOptions{}
	}
	file, size, err := openRegular("path", path)
	if err != nil {
		return nil, err
	}
	defer file.Close()
	capabilities, err := c.gate(ctx, "loadImage", func(h *HostCapabilities) bool { return h.Images }, "")
	if err != nil {
		return nil, err
	}
	if size > capabilities.MaxArchiveBytes {
		return nil, refuse("loadImage", codes.ResourceExhausted, KindResourceExhausted)
	}
	callCtx, cancel := context.WithTimeout(ctx, 1800000*time.Millisecond)
	defer cancel()
	stream, err := c.wire.LoadImage(callCtx)
	if err != nil {
		return nil, failure(ctx, "loadImage", err)
	}
	reply, err := upload(stream, func(send func(*wire.LoadImageRequest) error) error {
		header := &wire.LoadHeader{Tag: options.Tag}
		if err := send(&wire.LoadImageRequest{Part: &wire.LoadImageRequest_Header{Header: header}}); err != nil {
			return err
		}
		return pumpReader(file, func(chunk []byte) error {
			return send(&wire.LoadImageRequest{Part: &wire.LoadImageRequest_Data{Data: chunk}})
		})
	})
	if err != nil {
		return nil, failure(ctx, "loadImage", err)
	}
	return imageFromWire(reply)
}

// Writes the image as an OCI layout tar to a new file at `path`, atomically. An existing path is never overwritten and a failed save leaves no file.
func (c *Client) SaveImage(ctx context.Context, image ImageRef, path string) error {
	if err := checkText("path", path); err != nil {
		return err
	}
	if _, err := os.Lstat(path); err == nil {
		return &ConfigError{Field: "path", Problem: "already exists"}
	}
	imageHost, imageReference, err := imageParts("image", image)
	if err != nil {
		return err
	}
	if _, err := c.gate(ctx, "saveImage", func(h *HostCapabilities) bool { return h.Images }, ""); err != nil {
		return err
	}
	req := &wire.SaveImageRequest{HostId: imageHost, Reference: imageReference}
	callCtx, cancel := context.WithTimeout(ctx, 1800000*time.Millisecond)
	defer cancel()
	stream, err := c.wire.SaveImage(callCtx, req)
	if err != nil {
		return failure(ctx, "saveImage", err)
	}
	err = writeNew(path, func(write func([]byte) error) error {
		for {
			chunk, err := stream.Recv()
			if errors.Is(err, io.EOF) {
				return nil
			}
			if err != nil {
				return err
			}
			data, ok := chunk.GetPart().(*wire.SaveImageResponse_Data)
			if !ok {
				return invalidReply("image archive")
			}
			if err := write(data.Data); err != nil {
				return err
			}
		}
	})
	return failure(ctx, "saveImage", err)
}

// Lists the images in the host's catalog.
func (c *Client) ListImages(ctx context.Context) ([]Image, error) {
	req := &wire.ListImagesRequest{}
	if _, err := c.gate(ctx, "listImages", func(h *HostCapabilities) bool { return h.Images }, ""); err != nil {
		return nil, err
	}
	items := make([]Image, 0)
	seen := map[string]struct{}{}
	for {
		callCtx, cancel := context.WithTimeout(ctx, 5000*time.Millisecond)
		reply, err := c.wire.ListImages(callCtx, req)
		cancel()
		if err := failure(ctx, "listImages", err); err != nil {
			return nil, err
		}
		for _, entry := range reply.GetImages() {
			converted, err := imageFromWire(entry)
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

// Returns an image with its layers and config.
func (c *Client) InspectImage(ctx context.Context, image ImageRef) (*ImageDetail, error) {
	imageHost, imageReference, err := imageParts("image", image)
	if err != nil {
		return nil, err
	}
	req := &wire.InspectImageRequest{
		HostId:    imageHost,
		Reference: imageReference,
	}
	if _, err := c.gate(ctx, "inspectImage", func(h *HostCapabilities) bool { return h.Images }, ""); err != nil {
		return nil, err
	}
	callCtx, cancel := context.WithTimeout(ctx, 5000*time.Millisecond)
	defer cancel()
	reply, err := c.wire.InspectImage(callCtx, req)
	if err := failure(ctx, "inspectImage", err); err != nil {
		return nil, err
	}
	return imageDetailFromWire(reply)
}

// Points a tag at the image; a moved tag leaves the old content in place.
func (c *Client) TagImage(ctx context.Context, image ImageRef, tag string) (*Image, error) {
	imageHost, imageReference, err := imageParts("image", image)
	if err != nil {
		return nil, err
	}
	if err := checkText("tag", tag); err != nil {
		return nil, err
	}
	req := &wire.TagImageRequest{
		Image: &wire.ImageRef{HostId: imageHost, Reference: imageReference},
		Tag:   tag,
	}
	if _, err := c.gate(ctx, "tagImage", func(h *HostCapabilities) bool { return h.Images }, ""); err != nil {
		return nil, err
	}
	callCtx, cancel := context.WithTimeout(ctx, 120000*time.Millisecond)
	defer cancel()
	reply, err := c.wire.TagImage(callCtx, req)
	if err := failure(ctx, "tagImage", err); err != nil {
		return nil, err
	}
	return imageFromWire(reply)
}

// A tag reference only removes that tag. A digest reference deletes the content and every tag
// on it, unless a machine uses it: FAILED_PRECONDITION "image in use: <reference>".
func (c *Client) RemoveImage(ctx context.Context, image ImageRef) (*RemoveReport, error) {
	imageHost, imageReference, err := imageParts("image", image)
	if err != nil {
		return nil, err
	}
	req := &wire.RemoveImageRequest{
		HostId:    imageHost,
		Reference: imageReference,
	}
	if _, err := c.gate(ctx, "removeImage", func(h *HostCapabilities) bool { return h.Images }, ""); err != nil {
		return nil, err
	}
	callCtx, cancel := context.WithTimeout(ctx, 120000*time.Millisecond)
	defer cancel()
	reply, err := c.wire.RemoveImage(callCtx, req)
	if err := failure(ctx, "removeImage", err); err != nil {
		return nil, err
	}
	return removeReportFromWire(reply)
}

// pullReference is the shape PullImage accepts before asking the host.
var pullReference = regexp.MustCompile(`^[^\x00-\x1f\x7f]{1,255}$`)

// Download an image from a registry the host's policy names, verify every digest and add
// it to the catalog under its reference as a tag (none for a reference by digest).
func (c *Client) PullImage(ctx context.Context, reference string, options *PullImageOptions) (*Image, error) {
	if !pullReference.MatchString(reference) {
		return nil, &ConfigError{Field: "reference", Problem: "must be 1-255 characters without control characters"}
	}
	if options == nil {
		options = &PullImageOptions{}
	}
	req := &wire.PullImageRequest{
		Reference: reference,
		Platform:  options.Platform,
	}
	if _, err := c.gate(ctx, "pullImage", func(h *HostCapabilities) bool { return h.ImagePull }, ""); err != nil {
		return nil, err
	}
	callCtx, cancel := context.WithTimeout(ctx, 2100000*time.Millisecond)
	defer cancel()
	reply, err := c.wire.PullImage(callCtx, req)
	if err := failure(ctx, "pullImage", err); err != nil {
		return nil, err
	}
	return imageFromWire(reply)
}

// Deletes untagged, unused images and reports what was freed.
func (c *Client) PruneImages(ctx context.Context) (*PruneReport, error) {
	req := &wire.PruneImagesRequest{}
	if _, err := c.gate(ctx, "pruneImages", func(h *HostCapabilities) bool { return h.Images }, ""); err != nil {
		return nil, err
	}
	callCtx, cancel := context.WithTimeout(ctx, 120000*time.Millisecond)
	defer cancel()
	reply, err := c.wire.PruneImages(callCtx, req)
	if err := failure(ctx, "pruneImages", err); err != nil {
		return nil, err
	}
	return pruneReportFromWire(reply)
}
