package nestlet

import (
	"context"
	"errors"
	"io"
	"testing"

	"github.com/Luqueee/nestlet/sdks/go/wire"
	"google.golang.org/grpc"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/status"
)

type importTestConn struct {
	source SystemDiskSource
	reply  *wire.Disk
	err    error
	calls  int
}

func (*importTestConn) Invoke(context.Context, string, any, any, ...grpc.CallOption) error {
	return nil
}

func (*importTestConn) NewStream(context.Context, *grpc.StreamDesc, string, ...grpc.CallOption) (grpc.ClientStream, error) {
	return nil, io.EOF
}
func (*importTestConn) Close() error { return nil }
func (c *importTestConn) importSystemDisk(_ context.Context, source SystemDiskSource) (*wire.Disk, error) {
	c.calls++
	c.source = source
	return c.reply, c.err
}

func TestImportSystemDiskAPI(t *testing.T) {
	conn := &importTestConn{reply: &wire.Disk{DiskId: "base", Digest: "digest"}}
	client := newClient(conn, nil)
	defer client.Close()
	source := SystemDiskSource{Path: "/source", ID: "base", Role: "system"}
	disk, err := client.ImportSystemDisk(context.Background(), source)
	if err != nil || disk.ID != source.ID || disk.Digest != "digest" || conn.source != source {
		t.Fatalf("disk=%+v source=%+v err=%v", disk, conn.source, err)
	}
	for _, invalid := range []SystemDiskSource{{ID: "base", Role: "system"}, {Path: "/source", Role: "system"}, {Path: "/source", ID: "base"}} {
		if _, err := client.ImportSystemDisk(context.Background(), invalid); err == nil {
			t.Fatalf("accepted invalid source %+v", invalid)
		}
	}
	if conn.calls != 1 {
		t.Fatalf("invalid sources reached importer: %d calls", conn.calls)
	}
	conn.err = status.Error(codes.AlreadyExists, "duplicate")
	if _, err := client.ImportSystemDisk(context.Background(), source); err == nil {
		t.Fatal("duplicate import succeeded")
	}
	conn.err = nil
	conn.reply = &wire.Disk{}
	if _, err := client.ImportSystemDisk(context.Background(), source); err == nil {
		t.Fatal("accepted invalid disk response")
	}
}

func TestImportSystemDiskRejectsExternalHost(t *testing.T) {
	client, err := Dial("/nonexistent/nestlet.sock")
	if err != nil {
		t.Fatal(err)
	}
	defer client.Close()
	_, err = client.ImportSystemDisk(context.Background(), SystemDiskSource{Path: "/nonexistent/source", ID: "base", Role: "system"})
	if !errors.Is(err, ErrUnsupportedHost) {
		t.Fatalf("external import: %v", err)
	}
}
