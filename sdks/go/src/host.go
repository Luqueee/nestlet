package nestlet

import (
	"context"
	"path/filepath"
)

// ConnectOption configures the embedded runtime of [Connect].
type ConnectOption func(*storageOptions)

// storageOptions are passed on as they are: the runtime has the defaults and the checks.
type storageOptions struct {
	dataDir         string
	imageCacheLimit uint64
	err             error
}

// DataDir is the directory for images, prepared disks and disk snapshots, shared between programs.
// The default is the user's data directory. It must be on a local disk and closed to other users;
// a missing one is created.
func DataDir(dir string) ConnectOption {
	return func(o *storageOptions) {
		absolute, err := filepath.Abs(dir)
		if dir == "" {
			err = &ConfigError{Field: "DataDir", Problem: "must be the path of a directory"}
		}
		if err != nil {
			o.err = err
			return
		}
		o.dataDir = absolute
	}
}

// ImageCacheLimitMiB is the size above which pulled images that nothing uses are deleted, the
// least recently used first.
func ImageCacheLimitMiB(limit uint32) ConnectOption {
	return func(o *storageOptions) {
		if limit == 0 {
			o.err = &ConfigError{Field: "ImageCacheLimitMiB", Problem: "must be greater than zero"}
			return
		}
		o.imageCacheLimit = uint64(limit) << 20
	}
}

// Connect creates a client with its own in-process runtime. The runtime starts on the first RPC.
// Dial and DialTCP explicitly connect to an external host instead.
func Connect(ctx context.Context, options ...ConnectOption) (*Client, error) {
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	var chosen storageOptions
	for _, apply := range options {
		apply(&chosen)
	}
	if chosen.err != nil {
		return nil, chosen.err
	}
	conn, err := newEmbeddedConn(chosen)
	if err != nil {
		return nil, err
	}
	return newClient(conn, nil), nil
}
