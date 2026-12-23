//go:build linux && amd64 && cgo

package nestlet

import (
	"context"
	"errors"
	"net"
	"os"
	"path/filepath"
	"testing"
	"time"
)

func TestConnectIsLazyAndDoesNotUseTheUserSocketOrDaemon(t *testing.T) {
	dir := t.TempDir()
	t.Setenv("XDG_RUNTIME_DIR", dir)
	t.Setenv("PATH", dir)
	if err := os.Mkdir(filepath.Join(dir, "nestlet"), 0o700); err != nil {
		t.Fatal(err)
	}
	listener, err := net.ListenUnix("unix", &net.UnixAddr{Name: filepath.Join(dir, "nestlet/host.sock"), Net: "unix"})
	if err != nil {
		t.Fatal(err)
	}
	defer listener.Close()
	marker := filepath.Join(dir, "executed")
	if err := os.WriteFile(filepath.Join(dir, "nestletd"), []byte("#!/bin/sh\ntouch "+marker+"\n"), 0o700); err != nil {
		t.Fatal(err)
	}
	client, err := Connect(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	if err := client.Close(); err != nil {
		t.Fatal(err)
	}
	if err := listener.SetDeadline(time.Now().Add(20 * time.Millisecond)); err != nil {
		t.Fatal(err)
	}
	if conn, err := listener.Accept(); err == nil {
		conn.Close()
		t.Fatal("Connect contacted a daemon")
	}
	if _, err := os.Stat(marker); !errors.Is(err, os.ErrNotExist) {
		t.Fatalf("Connect launched a daemon: %v", err)
	}
}

func TestConnectRejectsCancelledContext(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	cancel()
	if _, err := Connect(ctx); !errors.Is(err, context.Canceled) {
		t.Fatalf("got %v", err)
	}
}

func TestConnectRefusesInvalidStorageOptions(t *testing.T) {
	for field, option := range map[string]ConnectOption{"DataDir": DataDir(""), "ImageCacheLimitMiB": ImageCacheLimitMiB(0)} {
		var config *ConfigError
		if _, err := Connect(context.Background(), option); !errors.As(err, &config) || config.Field != field {
			t.Fatalf("%s: %v", field, err)
		}
	}
	t.Setenv("NESTLET_DATA_DIR", "relative")
	var config *ConfigError
	if _, err := localConnect(context.Background()); !errors.As(err, &config) || config.Field != "NESTLET_DATA_DIR" {
		t.Fatalf("NESTLET_DATA_DIR: %v", err)
	}
}
