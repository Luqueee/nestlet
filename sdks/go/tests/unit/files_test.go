package unit

import (
	"github.com/Luqueee/nestlet/sdks/go/src"

	"context"
	"testing"

	"github.com/Luqueee/nestlet/sdks/go/tests/fakehost"
	"github.com/Luqueee/nestlet/sdks/go/wire"
	"google.golang.org/genproto/googleapis/rpc/errdetails"
	"google.golang.org/grpc"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/status"
)

type readLimitHost struct {
	*fakehost.Forward
	limits chan uint64
}

func (h *readLimitHost) DownloadMachineFile(r *wire.DownloadMachineFileRequest, s grpc.ServerStreamingServer[wire.DownloadMachineFileResponse]) error {
	h.limits <- r.MaxBytes
	if r.MaxBytes > h.Caps.MaxFileBytes {
		st, err := status.New(codes.InvalidArgument, "host limit").WithDetails(&errdetails.ErrorInfo{Reason: "invalid_argument"})
		if err != nil {
			return err
		}
		return st.Err()
	}
	return s.Send(&wire.DownloadMachineFileResponse{Data: []byte("x")})
}

func TestReadFileLimitIsDecidedByHost(t *testing.T) {
	h := &readLimitHost{Forward: fakehost.Offering(true), limits: make(chan uint64, 2)}
	h.Caps.Files = true
	h.Caps.MaxFileBytes = 1
	c := serveForward(t, h)
	m, err := c.Builder("m").System(nestlet.DiskID("base")).Start(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	files := m.Files()
	data, err := files.Read(context.Background(), "/x", &nestlet.FileReadOptions{MaxBytes: 0})
	if err != nil || string(data) != "x" || <-h.limits != 0 {
		t.Fatalf("default read: %q, %v", data, err)
	}
	_, err = files.Read(context.Background(), "/x", &nestlet.FileReadOptions{MaxBytes: 2})
	if nestlet.ReasonOf(err) != "invalid_argument" || <-h.limits != 2 {
		t.Fatalf("over limit: %v", err)
	}
}
