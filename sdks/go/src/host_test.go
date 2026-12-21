package nestlet

import (
	"context"
	"errors"
	"net"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

// fakeHost puts a `nestletd` shell script first on PATH; it follows the managed protocol by
// answering on fd 4.
func fakeHost(t *testing.T, body string) {
	t.Helper()
	bin := t.TempDir()
	if err := os.WriteFile(filepath.Join(bin, "nestletd"), []byte("#!/bin/sh\n"+body), 0o755); err != nil {
		t.Fatal(err)
	}
	t.Setenv("PATH", bin+":/usr/bin:/bin")
	t.Setenv("XDG_RUNTIME_DIR", t.TempDir())
}

// noSystemSocket points the system socket where nothing exists, so a test never meets a real host.
func noSystemSocket(t *testing.T) {
	t.Helper()
	saved := systemSocket
	systemSocket = filepath.Join(t.TempDir(), "absent/host.sock")
	t.Cleanup(func() { systemSocket = saved })
}

func TestConnectPrefersTheStandardSocketAndNeverStopsIt(t *testing.T) {
	noSystemSocket(t)
	runtime := t.TempDir()
	t.Setenv("XDG_RUNTIME_DIR", runtime)
	t.Setenv("PATH", "") // a private host would fail
	if err := os.Mkdir(filepath.Join(runtime, "nestlet"), 0o700); err != nil {
		t.Fatal(err)
	}
	socket := filepath.Join(runtime, "nestlet/host.sock")
	listener, err := net.Listen("unix", socket)
	if err != nil {
		t.Fatal(err)
	}
	defer listener.Close()
	client, err := Connect(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	if got := client.conn.Target(); got != "unix:"+socket {
		t.Fatalf("connected to %s", got)
	}
	if client.stop != nil {
		t.Fatal("a borrowed host has a stop function")
	}
	_ = client.Close()
}

func TestMissingHostOrAssetsIsASetupErrorNamingSetup(t *testing.T) {
	noSystemSocket(t)
	t.Setenv("PATH", t.TempDir())
	t.Setenv("XDG_RUNTIME_DIR", t.TempDir())
	var setup *SetupError
	if _, err := Connect(context.Background()); !errors.As(err, &setup) || !strings.Contains(err.Error(), "nestlet daemon install") {
		t.Fatalf("a missing nestletd gave %v", err)
	}
	fakeHost(t, "echo '{\"status\":\"error\",\"code\":\"server_exited\",\"message\":\"guest assets are not installed; run `nestlet daemon install`\",\"cleanup\":\"confirmed\"}' >&4\n")
	if _, err := Connect(context.Background()); !errors.As(err, &setup) {
		t.Fatalf("a host without assets gave %v", err)
	}
	fakeHost(t, "echo '{\"status\":\"error\",\"code\":\"config_invalid\",\"message\":\"bad\",\"cleanup\":\"none\"}' >&4\n")
	if _, err := Connect(context.Background()); err == nil || errors.As(err, &setup) {
		t.Fatalf("another startup failure gave %v", err)
	}
}

// systemHostAt binds a socket in a fresh directory and makes it the system socket.
func systemHostAt(t *testing.T) (dir string) {
	t.Helper()
	dir = t.TempDir()
	saved, savedOwner := systemSocket, systemOwner
	systemSocket, systemOwner = filepath.Join(dir, "host.sock"), uint32(os.Getuid())
	t.Cleanup(func() { systemSocket, systemOwner = saved, savedOwner })
	listener, err := net.Listen("unix", systemSocket)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { listener.Close() })
	return dir
}

func TestConnectPrefersTheSystemHostOverTheUserHost(t *testing.T) {
	systemHostAt(t)
	runtime := t.TempDir()
	t.Setenv("XDG_RUNTIME_DIR", runtime)
	t.Setenv("PATH", "")
	if err := os.Mkdir(filepath.Join(runtime, "nestlet"), 0o700); err != nil {
		t.Fatal(err)
	}
	user, err := net.Listen("unix", filepath.Join(runtime, "nestlet/host.sock"))
	if err != nil {
		t.Fatal(err)
	}
	defer user.Close()
	client, err := Connect(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	defer client.Close()
	if got := client.conn.Target(); got != "unix:"+systemSocket {
		t.Fatalf("connected to %s", got)
	}
}

func TestASystemSocketOfAnotherOwnerIsRefusedAndNamedInTheSetupError(t *testing.T) {
	dir := systemHostAt(t)
	t.Setenv("XDG_RUNTIME_DIR", t.TempDir())
	t.Setenv("PATH", t.TempDir())
	systemOwner++ // not the trusted owner
	var setup *SetupError
	_, err := Connect(context.Background())
	if !errors.As(err, &setup) || !strings.Contains(err.Error(), "refused the system host socket") {
		t.Fatalf("a planted socket gave %v", err)
	}
	// Owned by the right user but in a directory others can change: refused too.
	systemOwner--
	if err := os.Chmod(dir, 0o777); err != nil {
		t.Fatal(err)
	}
	if _, err := Connect(context.Background()); !errors.As(err, &setup) || !strings.Contains(err.Error(), "not writable") {
		t.Fatalf("a writable directory gave %v", err)
	}
}
