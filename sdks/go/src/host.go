package nestlet

import (
	"context"
	"errors"
	"net"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"time"
)

// socketWait bounds how long a private host has to answer ready.
const socketWait = 20 * time.Second

// SetupError means no host can run here: `nestlet-host` is not on PATH, or the host reports that
// its guest assets or /dev/kvm are missing. Its message names `nestlet setup`.
type SetupError struct {
	Reason string
	Err    error
}

func (e *SetupError) Error() string { return "nestlet: " + e.Reason }
func (e *SetupError) Unwrap() error { return e.Err }

// standardSocket is $XDG_RUNTIME_DIR/nestlet/host.sock, or "" without an absolute runtime directory.
func standardSocket() string {
	runtime := os.Getenv("XDG_RUNTIME_DIR")
	if !filepath.IsAbs(runtime) {
		return ""
	}
	return filepath.Join(runtime, "nestlet/host.sock")
}

// Connect returns a client for the host this user would use: the standard socket
// ($XDG_RUNTIME_DIR/nestlet/host.sock) when something accepts connections there (a running daemon
// or socket activation; closing the client never stops it), else a private `nestlet-host
// --managed` found on PATH, else from the engine (a directory with the host, QEMU and the guest assets,
// downloaded once into the user cache; KVM is still needed), stopped by Close. A private host reads the same optional host.json and
// finds the same installed guest assets as any host; nothing configures it here. When no host can run (`nestlet-host` missing, assets not installed, no usable
// /dev/kvm) the error is a *SetupError naming `nestlet setup`. Use Dial for a socket you name.
func Connect(ctx context.Context) (*Client, error) {
	if socket := standardSocket(); socket != "" {
		var dialer net.Dialer
		if conn, err := dialer.DialContext(ctx, "unix", socket); err == nil {
			_ = conn.Close()
			return Dial(socket)
		}
	}
	client, err := startLocal(ctx)
	switch {
	case errors.Is(err, exec.ErrNotFound):
		return nil, &SetupError{Reason: "nestlet-host was not found on PATH and no engine is available: install Nestlet and run `nestlet setup`", Err: err}
	case err != nil && strings.Contains(err.Error(), "nestlet setup"):
		return nil, &SetupError{Reason: strings.TrimPrefix(err.Error(), "nestlet: "), Err: err}
	}
	return client, err
}
