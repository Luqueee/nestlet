package nestlet

import (
	"context"
	"testing"

	"github.com/Luqueee/nestlet/sdks/go/wire"
	"google.golang.org/genproto/googleapis/rpc/errdetails"
	"google.golang.org/grpc"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/status"
)

type readLimitHost struct {
	*forwardHost
	limits chan uint64
}

func (h *readLimitHost) DownloadMachineFile(r *wire.DownloadMachineFileRequest, s grpc.ServerStreamingServer[wire.DownloadMachineFileResponse]) error {
	h.limits <- r.MaxBytes
	if r.MaxBytes > h.caps.MaxFileBytes {
		st, err := status.New(codes.InvalidArgument, "host limit").WithDetails(&errdetails.ErrorInfo{Reason: "invalid_argument"})
		if err != nil {
			return err
		}
		return st.Err()
	}
	return s.Send(&wire.DownloadMachineFileResponse{Data: []byte("x")})
}

func TestReadFileLimitIsDecidedByHost(t *testing.T) {
	h := &readLimitHost{forwardHost: offering(true), limits: make(chan uint64, 2)}
	h.caps.Files = true
	h.caps.MaxFileBytes = 1
	c := serveForward(t, h)
	files := (&Machine{client: c, id: "m1"}).Files()
	data, err := files.Read(context.Background(), "/x", &FileReadOptions{MaxBytes: 0})
	if err != nil || string(data) != "x" || <-h.limits != 0 {
		t.Fatalf("default read: %q, %v", data, err)
	}
	_, err = files.Read(context.Background(), "/x", &FileReadOptions{MaxBytes: 2})
	if ReasonOf(err) != "invalid_argument" || <-h.limits != 2 {
		t.Fatalf("over limit: %v", err)
	}
}
