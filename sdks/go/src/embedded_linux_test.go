//go:build linux && amd64 && cgo

package nestlet

import (
	"context"
	"crypto/sha256"
	"errors"
	"io"
	"os"
	"runtime"
	"sync"
	"testing"
	"time"

	"github.com/Luqueee/nestlet/sdks/go/wire"
	"google.golang.org/genproto/googleapis/rpc/errdetails"
	"google.golang.org/grpc"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/status"
	"google.golang.org/protobuf/proto"
)

func TestEmbeddedStatusPreservesDetails(t *testing.T) {
	original, err := status.New(codes.FailedPrecondition, "not ready").WithDetails(&errdetails.ErrorInfo{Reason: "ENGINE_NOT_READY", Domain: "nestlet"})
	if err != nil {
		t.Fatal(err)
	}
	encoded, err := proto.Marshal(original.Proto())
	if err != nil {
		t.Fatal(err)
	}
	result := status.Convert(statusFromEmbedded(int32(codes.FailedPrecondition), []byte("not ready"), encoded))
	if result.Code() != codes.FailedPrecondition || result.Message() != "not ready" {
		t.Fatalf("status: %v", result)
	}
	details := result.Details()
	if len(details) != 1 {
		t.Fatalf("details: %v", details)
	}
	info, ok := details[0].(*errdetails.ErrorInfo)
	if !ok || info.Reason != "ENGINE_NOT_READY" {
		t.Fatalf("detail: %v", details[0])
	}
}

type blockingCloseConn struct {
	started, finish chan struct{}
	once            sync.Once
}

func (*blockingCloseConn) Invoke(context.Context, string, any, any, ...grpc.CallOption) error {
	return nil
}

func (*blockingCloseConn) NewStream(context.Context, *grpc.StreamDesc, string, ...grpc.CallOption) (grpc.ClientStream, error) {
	return nil, io.EOF
}

func (c *blockingCloseConn) Close() error {
	c.once.Do(func() { close(c.started) })
	<-c.finish
	return errors.New("cleanup failed")
}

func TestConcurrentCloseWaitsForConfirmedCleanup(t *testing.T) {
	conn := &blockingCloseConn{started: make(chan struct{}), finish: make(chan struct{})}
	client := newClient(conn, nil)
	results := make(chan error, 2)
	go func() { results <- client.Close() }()
	<-conn.started
	go func() { results <- client.Close() }()
	select {
	case err := <-results:
		t.Fatalf("Close returned before cleanup: %v", err)
	case <-time.After(20 * time.Millisecond):
	}
	close(conn.finish)
	for range 2 {
		if err := <-results; err == nil || err.Error() != "cleanup failed" {
			t.Fatalf("Close returned %v", err)
		}
	}
}

// Run with a bootable guest-agent image and KVM to exercise real disk import.
func TestEmbeddedImportSystemDisk(t *testing.T) {
	path := os.Getenv("NESTLET_TEST_SYSTEM_DISK")
	if path == "" {
		t.Skip("set NESTLET_TEST_SYSTEM_DISK to a bootable guest-agent image with /dev/kvm")
	}
	digest := func() [32]byte {
		t.Helper()
		f, err := os.Open(path)
		if err != nil {
			t.Fatal(err)
		}
		defer f.Close()
		h := sha256.New()
		if _, err := io.Copy(h, f); err != nil {
			t.Fatal(err)
		}
		var sum [32]byte
		copy(sum[:], h.Sum(nil))
		return sum
	}
	before := digest()
	client, err := Connect(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	defer client.Close()
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Minute)
	defer cancel()
	source := SystemDiskSource{Path: path, ID: "imported-base", Role: "system"}
	canceled, stop := context.WithCancel(ctx)
	stop()
	if _, err := client.ImportSystemDisk(canceled, source); !errors.Is(err, context.Canceled) {
		t.Fatalf("canceled import: %v", err)
	}
	disk, err := client.ImportSystemDisk(ctx, source)
	if err != nil || disk.ID != source.ID {
		t.Fatalf("import: disk=%+v err=%v", disk, err)
	}
	if _, err := client.ImportSystemDisk(ctx, source); err == nil {
		t.Fatal("duplicate import succeeded")
	}
	invalid := t.TempDir() + "/invalid.qcow2"
	if err := os.WriteFile(invalid, []byte("not qcow2"), 0o600); err != nil {
		t.Fatal(err)
	}
	if _, err := client.ImportSystemDisk(ctx, SystemDiskSource{Path: invalid, ID: "invalid-base", Role: "system"}); err == nil {
		t.Fatal("invalid image accepted")
	}
	if _, err := client.OpenDisk(ctx, "invalid-base"); err == nil {
		t.Fatal("invalid image was published")
	}
	machine, err := client.Builder("import-test").System(disk).Start(ctx)
	if err != nil {
		t.Fatalf("boot imported disk: %v", err)
	}
	if _, err := machine.Snapshot(ctx, "import-snapshot", &SnapshotOptions{Memory: true}); err != nil {
		t.Fatalf("snapshot imported disk: %v", err)
	}
	if _, err := machine.Fork(ctx, nil); err != nil {
		t.Fatalf("fork imported disk: %v", err)
	}
	if after := digest(); after != before {
		t.Fatal("import modified the source image")
	}
}

// Run with a generated engine and KVM to exercise actual ABI dispatch and cancellation.
func TestEmbeddedRealDispatchAndCancellation(t *testing.T) {
	if os.Getenv("NESTLET_GO_EMBEDDED_TEST") != "1" {
		t.Skip("set NESTLET_GO_EMBEDDED_TEST=1 with /dev/kvm")
	}
	client, err := Connect(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	defer client.Close()
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	if _, err := client.Negotiate(ctx); err != nil {
		t.Fatal(err)
	}
	unary, err := client.conn.NewStream(ctx, &grpc.StreamDesc{}, "/nestlet.machines.v1.MachinesService/GetMachine")
	if err != nil {
		t.Fatal(err)
	}
	request := &wire.GetMachineRequest{MachineId: "00000000-0000-4000-8000-000000000000"}
	if err := unary.SendMsg(request); err != nil {
		t.Fatal(err)
	}
	request.MachineId = "not-valid"
	runtime.GC()
	if err := unary.CloseSend(); err != nil {
		t.Fatal(err)
	}
	if err := unary.RecvMsg(&wire.Machine{}); status.Code(err) != codes.NotFound {
		t.Fatalf("request changed after send: %v", err)
	}
	streamCtx, stop := context.WithCancel(ctx)
	stream, err := client.wire.RunMachineProcess(streamCtx)
	if err != nil {
		t.Fatal(err)
	}
	stop()
	_, err = stream.Recv()
	if status.Code(err) != codes.Canceled {
		t.Fatalf("cancelled stream returned %v", err)
	}
}
