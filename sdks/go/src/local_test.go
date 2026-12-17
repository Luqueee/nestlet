package nestlet

import (
	"context"
	"errors"
	"fmt"
	"io"
	"net"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/Luqueee/nestlet/sdks/go/tests/fakehost"
	"github.com/Luqueee/nestlet/sdks/go/wire"
	"google.golang.org/grpc"
	"google.golang.org/protobuf/types/known/timestamppb"
)

type localTestHost struct{ *fakehost.Forward }

func (h *localTestHost) CreateMachine(ctx context.Context, r *wire.CreateMachineRequest) (*wire.Machine, error) {
	if r.GetImage() != nil {
		file, err := os.OpenFile(os.Getenv("NESTLET_LOCAL_LOG"), os.O_CREATE|os.O_APPEND|os.O_WRONLY, 0o600)
		if err != nil {
			return nil, err
		}
		_, _ = fmt.Fprintf(file, "image:%s\n", r.GetImage().GetReference())
		_ = file.Close()
	}
	return h.Forward.CreateMachine(ctx, r)
}

func (h *localTestHost) CreateSnapshot(_ context.Context, r *wire.CreateSnapshotRequest) (*wire.Snapshot, error) {
	return &wire.Snapshot{Name: r.GetName(), Id: "snapshot-1", SourceMachineId: "m1", ContainsMemory: true, CreateTime: timestamppb.Now()}, nil
}

func (h *localTestHost) DeleteSnapshot(_ context.Context, r *wire.DeleteSnapshotRequest) (*wire.Snapshot, error) {
	return &wire.Snapshot{Name: r.GetName(), Id: "snapshot-1", SourceMachineId: "m1", ContainsMemory: true, CreateTime: timestamppb.Now()}, nil
}

func (h *localTestHost) RestoreSnapshot(context.Context, *wire.RestoreSnapshotRequest) (*wire.RestoreSnapshotResponse, error) {
	return &wire.RestoreSnapshotResponse{Machine: &wire.Machine{MachineId: "restored", State: wire.MachineState_MACHINE_STATE_RUNNING}}, nil
}

// TestManagedHelper is run in a subprocess as the managed host for the tests below.
func TestManagedHelper(t *testing.T) {
	if os.Getenv("NESTLET_LOCAL_HELPER") == "" {
		return
	}
	log := func(text string) {
		file, err := os.OpenFile(os.Getenv("NESTLET_LOCAL_LOG"), os.O_CREATE|os.O_APPEND|os.O_WRONLY, 0o600)
		if err != nil {
			os.Exit(2)
		}
		_, _ = file.WriteString(text + "\n")
		_ = file.Close()
	}
	listener, err := net.Listen("unix", os.Args[len(os.Args)-1])
	if err != nil {
		os.Exit(2)
	}
	server := grpc.NewServer()
	host := fakehost.Offering(false)
	host.Caps.MemoryCheckpoint = true
	wire.RegisterMachinesServiceServer(server, &localTestHost{host})
	go func() { _ = server.Serve(listener) }()
	log("start")
	ready := os.NewFile(4, "ready")
	if os.Getenv("NESTLET_LOCAL_STALL") != "1" {
		_, _ = ready.WriteString("{\"status\":\"ready\"}\n")
		_ = ready.Close()
	}
	lifetime := os.NewFile(3, "lifetime")
	_, _ = io.Copy(io.Discard, lifetime)
	server.Stop()
	log("stop")
	if os.Getenv("NESTLET_LOCAL_UNCERTAIN") == "1" {
		os.Exit(70)
	}
	os.Exit(0)
}

func localHelper(t *testing.T) (string, string) {
	t.Helper()
	dir := t.TempDir()
	binary, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	script := fmt.Sprintf("#!/bin/sh\nexec %q -test.run=^TestManagedHelper$ -- \"$@\"\n", binary)
	if err := os.WriteFile(filepath.Join(dir, "nestlet-host"), []byte(script), 0o700); err != nil {
		t.Fatal(err)
	}
	log := filepath.Join(dir, "events")
	t.Setenv("PATH", dir)
	t.Setenv("NESTLET_LOCAL_HELPER", "1")
	t.Setenv("NESTLET_LOCAL_LOG", log)
	return dir, log
}

func TestLocalMachinesShareHostAndSnapshotKeepsItAlive(t *testing.T) {
	_, log := localHelper(t)
	ctx := context.Background()
	first, err := StartSystem(ctx, "base")
	if err != nil {
		t.Fatal(err)
	}
	second, err := StartSystem(ctx, "base")
	if err != nil {
		t.Fatal(err)
	}
	snapshot, err := first.Snapshot(ctx, "saved", nil)
	if err != nil {
		t.Fatal(err)
	}
	if err := first.Destroy(ctx); err != nil {
		t.Fatal(err)
	}
	if err := second.Destroy(ctx); err != nil {
		t.Fatal(err)
	}
	events, err := os.ReadFile(log)
	if err != nil || string(events) != "start\n" {
		t.Fatalf("host stopped while snapshot exists: %q, %v", events, err)
	}
	restored, err := snapshot.Restore(ctx, nil)
	if err != nil {
		t.Fatal(err)
	}
	if err := snapshot.Remove(ctx); err != nil {
		t.Fatal(err)
	}
	if err := restored.Destroy(ctx); err != nil {
		t.Fatal(err)
	}
	events, err = os.ReadFile(log)
	if err != nil || string(events) != "start\nstop\n" {
		t.Fatalf("expected one host and confirmed shutdown: %q, %v", events, err)
	}
}

func TestLocalClientSharesHostWithMachines(t *testing.T) {
	_, log := localHelper(t)
	ctx := context.Background()
	client, err := OpenLocal(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := client.Negotiate(ctx); err != nil {
		t.Fatal(err)
	}
	machine, err := StartSystem(ctx, "base")
	if err != nil {
		t.Fatal(err)
	}
	if err := client.Close(); err != nil {
		t.Fatal(err)
	}
	if err := client.Close(); err != nil {
		t.Fatal(err)
	}
	events, err := os.ReadFile(log)
	if err != nil || string(events) != "start\n" {
		t.Fatalf("host stopped while machine exists: %q, %v", events, err)
	}
	if err := machine.Destroy(ctx); err != nil {
		t.Fatal(err)
	}
	events, err = os.ReadFile(log)
	if err != nil || string(events) != "start\nstop\n" {
		t.Fatalf("expected one host and confirmed shutdown: %q, %v", events, err)
	}
}

func TestLocalStartBootsImageWithoutSocket(t *testing.T) {
	_, log := localHelper(t)
	machine, err := Start(context.Background(), "app:latest")
	if err != nil {
		t.Fatal(err)
	}
	if err := machine.Destroy(context.Background()); err != nil {
		t.Fatal(err)
	}
	events, err := os.ReadFile(log)
	if err != nil || string(events) != "start\nimage:app:latest\nstop\n" {
		t.Fatalf("expected image request and confirmed shutdown: %q, %v", events, err)
	}
}

func TestLocalHostCancellationStopsStartup(t *testing.T) {
	dir, _ := localHelper(t)
	t.Setenv("TMPDIR", dir)
	t.Setenv("NESTLET_LOCAL_STALL", "1")
	ctx, cancel := context.WithTimeout(context.Background(), 100*time.Millisecond)
	defer cancel()
	if _, err := startLocal(ctx); !errors.Is(err, context.DeadlineExceeded) {
		t.Fatalf("expected deadline error, got %v", err)
	}
	matches, err := filepath.Glob(filepath.Join(dir, "nestlet-*"))
	if err != nil || len(matches) != 1 {
		t.Fatalf("expected only the executable after cleanup, got %v, %v", matches, err)
	}
}

func TestLocalHostRetainsDirectoryWhenShutdownIsUncertain(t *testing.T) {
	dir, _ := localHelper(t)
	t.Setenv("TMPDIR", dir)
	t.Setenv("NESTLET_LOCAL_UNCERTAIN", "1")
	client, err := startLocal(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	err = client.Close()
	if err == nil || !strings.Contains(err.Error(), "retained directory") {
		t.Fatalf("expected uncertain cleanup, got %v", err)
	}
	matches, err := filepath.Glob(filepath.Join(dir, "nestlet-*"))
	if err != nil || len(matches) != 2 { // executable and retained private directory
		t.Fatalf("expected retained directory, got %v, %v", matches, err)
	}
}
