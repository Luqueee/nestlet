package nestlet

import (
	"context"
	"errors"
	"fmt"
	"net"
	"os"
	"path/filepath"
	"testing"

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
	return &wire.Snapshot{Name: r.GetName(), Id: "snapshot-1", SourceMachineId: "m1", ContainsMemory: r.GetKind() == wire.SnapshotKind_SNAPSHOT_KIND_MEMORY, CreateTime: timestamppb.Now()}, nil
}

func (h *localTestHost) DeleteSnapshot(_ context.Context, r *wire.DeleteSnapshotRequest) (*wire.Snapshot, error) {
	return &wire.Snapshot{Name: r.GetName(), Id: "snapshot-1", SourceMachineId: "m1", ContainsMemory: true, CreateTime: timestamppb.Now()}, nil
}

func (h *localTestHost) RestoreSnapshot(context.Context, *wire.RestoreSnapshotRequest) (*wire.RestoreSnapshotResponse, error) {
	return &wire.RestoreSnapshotResponse{Machine: &wire.Machine{MachineId: "restored", State: wire.MachineState_MACHINE_STATE_RUNNING}}, nil
}

func localHelper(t *testing.T) (string, string) {
	t.Helper()
	dir := t.TempDir()
	log := filepath.Join(dir, "events")
	t.Setenv("NESTLET_LOCAL_LOG", log)
	if err := os.WriteFile(log, []byte("start\n"), 0o600); err != nil {
		t.Fatal(err)
	}
	listener, err := net.Listen("unix", filepath.Join(dir, "host.sock"))
	if err != nil {
		t.Fatal(err)
	}
	server := grpc.NewServer()
	host := fakehost.Offering(false)
	host.Caps.MemoryCheckpoint = true
	host.Caps.DiskSnapshots = true
	wire.RegisterMachinesServiceServer(server, &localTestHost{host})
	go func() { _ = server.Serve(listener) }()
	client, err := connect("unix:"+filepath.Join(dir, "host.sock"), func() error {
		server.Stop()
		_ = listener.Close()
		file, err := os.OpenFile(log, os.O_APPEND|os.O_WRONLY, 0)
		if err != nil {
			return err
		}
		_, err = file.WriteString("stop\n")
		return errors.Join(err, file.Close())
	})
	if err != nil {
		t.Fatal(err)
	}
	local.Lock()
	local.session = &localSession{client: client}
	local.failure = nil
	local.Unlock()
	t.Cleanup(func() {
		_ = client.Close()
		server.Stop()
		_ = listener.Close()
		local.Lock()
		local.session = nil
		local.failure = nil
		local.Unlock()
	})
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
	snapshot, err := first.Snapshot(ctx, "saved", &SnapshotOptions{Memory: true})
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

func TestDiskSnapshotDoesNotKeepHostAlive(t *testing.T) {
	_, log := localHelper(t)
	ctx := context.Background()
	machine, err := StartSystem(ctx, "base")
	if err != nil {
		t.Fatal(err)
	}
	snapshot, err := machine.Snapshot(ctx, "saved", nil)
	if err != nil || snapshot.ContainsMemory {
		t.Fatalf("expected a disk snapshot: %+v, %v", snapshot, err)
	}
	if err := machine.Destroy(ctx); err != nil {
		t.Fatal(err)
	}
	events, err := os.ReadFile(log)
	if err != nil || string(events) != "start\nstop\n" {
		t.Fatalf("a disk snapshot kept the host: %q, %v", events, err)
	}
}
