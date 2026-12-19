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

// fakeHost puts a `nestlet-host` shell script first on PATH; it follows the managed protocol by
// answering on fd 4.
func fakeHost(t *testing.T, body string) {
	t.Helper()
	bin := t.TempDir()
	if err := os.WriteFile(filepath.Join(bin, "nestlet-host"), []byte("#!/bin/sh\n"+body), 0o755); err != nil {
		t.Fatal(err)
	}
	t.Setenv("PATH", bin+":/usr/bin:/bin")
	t.Setenv("XDG_RUNTIME_DIR", t.TempDir())
}

func TestConnectPrefersTheStandardSocketAndNeverStopsIt(t *testing.T) {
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
	t.Setenv("PATH", t.TempDir())
	t.Setenv("XDG_RUNTIME_DIR", t.TempDir())
	var setup *SetupError
	if _, err := Connect(context.Background()); !errors.As(err, &setup) || !strings.Contains(err.Error(), "nestlet setup") {
		t.Fatalf("a missing nestlet-host gave %v", err)
	}
	fakeHost(t, "echo '{\"status\":\"error\",\"code\":\"server_exited\",\"message\":\"guest assets are not installed; run `nestlet setup`\",\"cleanup\":\"confirmed\"}' >&4\n")
	if _, err := Connect(context.Background()); !errors.As(err, &setup) {
		t.Fatalf("a host without assets gave %v", err)
	}
	fakeHost(t, "echo '{\"status\":\"error\",\"code\":\"config_invalid\",\"message\":\"bad\",\"cleanup\":\"none\"}' >&4\n")
	if _, err := Connect(context.Background()); err == nil || errors.As(err, &setup) {
		t.Fatalf("another startup failure gave %v", err)
	}
}
