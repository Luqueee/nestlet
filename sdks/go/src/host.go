package nestlet

import (
	"context"
	"errors"
	"net"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"syscall"
	"time"
)

// socketWait bounds how long a private host has to answer ready.
const socketWait = 20 * time.Second

// SetupError means no host can run here: `nestletd` is not on PATH, or the host reports that
// its guest assets or /dev/kvm are missing. Its message names `nestlet daemon install`.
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

// The system host's socket and the only user id allowed to own it and its directory; tests change them.
var (
	systemSocket        = "/run/nestlet/host.sock"
	systemOwner  uint32 = 0
)

// systemTrust reports whether the system socket may be used: trusted when root owns it and its
// directory and others cannot change the directory; refused (with the reason) when it exists
// but is not; neither when there is nothing at the path.
func systemTrust() (trusted bool, refused string) {
	dir, err := os.Lstat(filepath.Dir(systemSocket))
	if err != nil {
		return false, ""
	}
	file, err := os.Lstat(systemSocket)
	if err != nil {
		return false, ""
	}
	owner := func(info os.FileInfo) bool {
		stat, ok := info.Sys().(*syscall.Stat_t)
		return ok && stat.Uid == systemOwner
	}
	// The socket itself is mode 0666 by design: only its owner counts.
	switch {
	case !dir.IsDir() || !owner(dir) || dir.Mode().Perm()&0o022 != 0:
		return false, "its directory must be owned by root and not writable by others"
	case file.Mode()&os.ModeSocket == 0 || !owner(file):
		return false, "it must be a socket owned by root"
	}
	return true, ""
}

// answers reports whether something accepts connections at socket.
func answers(ctx context.Context, socket string) bool {
	var dialer net.Dialer
	conn, err := dialer.DialContext(ctx, "unix", socket)
	if err == nil {
		_ = conn.Close()
	}
	return err == nil
}

// Connect returns a client for the host this user would use: the system host's socket
// (/run/nestlet/host.sock) when root owns it and something accepts connections there, else the
// user's ($XDG_RUNTIME_DIR/nestlet/host.sock) when something accepts connections there (a running daemon
// or socket activation; closing the client never stops it), else a private `nestletd
// --managed` found on PATH, else from the engine (a directory with the host, QEMU and the guest assets,
// downloaded once into the user cache; KVM is still needed), stopped by Close. A private host reads the same optional host.json and
// finds the same installed guest assets as any host; nothing configures it here. When no host can run (`nestletd` missing, assets not installed, no usable
// /dev/kvm) the error is a *SetupError naming `nestlet daemon install`. Use Dial for a socket you name.
func Connect(ctx context.Context) (*Client, error) {
	trusted, refused := systemTrust()
	if trusted && answers(ctx, systemSocket) {
		return Dial(systemSocket)
	}
	if socket := standardSocket(); socket != "" && answers(ctx, socket) {
		return Dial(socket)
	}
	client, err := startLocal(ctx)
	if refused != "" {
		refused = " (refused the system host socket " + systemSocket + ": " + refused + ")"
	}
	switch {
	case errors.Is(err, exec.ErrNotFound):
		return nil, &SetupError{Reason: "nestletd was not found on PATH and no engine is available: install Nestlet and run `nestlet daemon install`" + refused, Err: err}
	case err != nil && strings.Contains(err.Error(), "nestlet daemon install"):
		return nil, &SetupError{Reason: strings.TrimPrefix(err.Error(), "nestlet: ") + refused, Err: err}
	}
	return client, err
}
