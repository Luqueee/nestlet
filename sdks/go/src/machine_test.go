package nestlet

import (
	"context"
	"errors"
	"google.golang.org/genproto/googleapis/rpc/errdetails"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/status"
	"google.golang.org/protobuf/types/known/timestamppb"
	"net"
	"os"
	"path/filepath"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"google.golang.org/grpc"

	"github.com/Luqueee/nestlet/sdks/go/internal/wire"
)

func at(ms int64) time.Time { return time.UnixMilli(ms).UTC() }

func configured(ms int64) *MachineNetwork {
	return &MachineNetwork{State: NetworkStateConfigured, Mode: "dhcp", Address: "10.0.0.2", Mac: "m", ObservedAt: at(ms)}
}

func TestObservationPolicy(t *testing.T) {
	m := &Machine{state: MachineStateRunning}
	m.observe(configured(200), true)
	m.observe(configured(100), false) // an older observation never replaces a newer one
	if m.Network().ObservedAt != at(200) {
		t.Fatalf("older observation replaced a newer one: %v", m.Network().ObservedAt)
	}
	m.observe(nil, false) // the owner stream omitting the network leaves it alone
	if m.IP() != "10.0.0.2" {
		t.Fatal("an owner message without a network cleared it")
	}
	m.observe(nil, true) // the answer to a direct request is authoritative
	if m.Network() != nil || m.IP() != "" {
		t.Fatal("a direct reply without a network kept an old one")
	}
}

func TestStoppedMachineHasNoAddress(t *testing.T) {
	m := &Machine{client: &Client{machines: map[*Machine]struct{}{}}, state: MachineStateRunning}
	m.observe(configured(1), true)
	m.take(&MachineReply{State: MachineStateStopped, Network: configured(2)})
	n := m.Network()
	if n.State != NetworkStateUnknown || n.Address != "" || n.Gateway != "" || n.Prefix != 0 || n.DNS != nil {
		t.Fatalf("a stopped machine kept its address: %+v", n)
	}
}

type host struct {
	wire.UnimplementedMachinesServiceServer
	own     func(*wire.OwnMachineRequest, grpc.ServerStreamingServer[wire.Machine]) error
	inspect func() *wire.Machine // nil: the host does not know the machine
	deletes atomic.Int32
	mu      sync.Mutex
}

func (h *host) OwnMachine(r *wire.OwnMachineRequest, s grpc.ServerStreamingServer[wire.Machine]) error {
	return h.own(r, s)
}

func (h *host) GetMachine(context.Context, *wire.GetMachineRequest) (*wire.Machine, error) {
	if m := h.inspect(); m != nil {
		return m, nil
	}
	return nil, status.Error(codes.NotFound, "unknown machine")
}

func (h *host) DeleteMachine(_ context.Context, r *wire.DeleteMachineRequest) (*wire.Machine, error) {
	h.deletes.Add(1)
	return &wire.Machine{MachineId: r.GetMachineId(), State: wire.MachineState_MACHINE_STATE_DESTROYED}, nil
}

func serve(t *testing.T, h *host) *Client {
	t.Helper()
	path := filepath.Join(t.TempDir(), "s.sock")
	lis, err := net.Listen("unix", path)
	if err != nil {
		t.Fatal(err)
	}
	s := grpc.NewServer()
	wire.RegisterMachinesServiceServer(s, h)
	go func() { _ = s.Serve(lis) }()
	t.Cleanup(s.Stop)
	c, err := Dial(path)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = c.Close() })
	return c
}

func eventually(t *testing.T, what string, ok func() bool) {
	t.Helper()
	for deadline := time.Now().Add(5 * time.Second); time.Now().Before(deadline); time.Sleep(10 * time.Millisecond) {
		if ok() {
			return
		}
	}
	t.Fatalf("timed out waiting for %s", what)
}

func running(id string) *wire.Machine {
	return &wire.Machine{MachineId: id, State: wire.MachineState_MACHINE_STATE_RUNNING}
}

func TestOwnerStreamFeedsObservationAndClientCloseEndsIt(t *testing.T) {
	ended := make(chan struct{})
	h := &host{own: func(r *wire.OwnMachineRequest, s grpc.ServerStreamingServer[wire.Machine]) error {
		m := running(r.GetMachineId())
		m.Network = &wire.NetworkStatus{State: wire.NetworkStatus_STATE_CONFIGURED, Mode: "dhcp", Mac: "m", Address: "10.0.0.9", ObserveTime: timestamppb.New(time.UnixMilli(5))}
		if err := s.Send(m); err != nil {
			return err
		}
		<-s.Context().Done()
		close(ended)
		return nil
	}}
	c := serve(t, h)
	m := c.adopt(&MachineReply{ID: "m1", State: MachineStateRunning}, nil)
	eventually(t, "the observation", func() bool { return m.IP() == "10.0.0.9" })
	_ = c.Close()
	select {
	case <-ended:
	case <-time.After(5 * time.Second):
		t.Fatal("closing the client left the owner stream open")
	}
}

func TestOwnerStreamEndingAsksTheHost(t *testing.T) {
	h := &host{
		own: func(*wire.OwnMachineRequest, grpc.ServerStreamingServer[wire.Machine]) error { return nil },
		inspect: func() *wire.Machine {
			return &wire.Machine{MachineId: "m2", State: wire.MachineState_MACHINE_STATE_DESTROYED}
		},
	}
	c := serve(t, h)
	m := c.adopt(&MachineReply{ID: "m2", State: MachineStateRunning}, nil)
	eventually(t, "the refresh after the stream ended", func() bool { return m.State() == MachineStateDestroyed })
	eventually(t, "the client to forget the machine", func() bool {
		c.mu.Lock()
		defer c.mu.Unlock()
		_, held := c.machines[m]
		return !held
	})
}

func TestNegotiateIsMemoizedOnSuccessOnly(t *testing.T) {
	var m memo[int]
	calls := 0
	if _, err := m.get(func() (*int, error) { calls++; return nil, &Error{} }); err == nil {
		t.Fatal("failure swallowed")
	}
	one := 1
	for range 3 {
		if v, err := m.get(func() (*int, error) { calls++; return &one, nil }); err != nil || *v != 1 {
			t.Fatal(err)
		}
	}
	if calls != 2 {
		t.Fatalf("calls=%d", calls)
	}
}

type builder struct {
	wire.UnimplementedMachinesServiceServer
	err error
}

func (b *builder) NegotiateCapabilities(context.Context, *wire.NegotiateCapabilitiesRequest) (*wire.NegotiateCapabilitiesResponse, error) {
	return &wire.NegotiateCapabilitiesResponse{Build: true}, nil
}

func (b *builder) BuildImage(s grpc.ClientStreamingServer[wire.BuildImageRequest, wire.BuildImageResponse]) error {
	if _, err := s.Recv(); err != nil {
		return err
	}
	return b.err
}

func TestBuildFailureExposesTheHostDiagnostics(t *testing.T) {
	st, err := status.New(codes.InvalidArgument, "line 2: ADD is not supported").WithDetails(&errdetails.ErrorInfo{Reason: "invalid_argument"})
	if err != nil {
		t.Fatal(err)
	}
	path := filepath.Join(t.TempDir(), "s.sock")
	lis, _ := net.Listen("unix", path)
	s := grpc.NewServer()
	wire.RegisterMachinesServiceServer(s, &builder{err: st.Err()})
	go func() { _ = s.Serve(lis) }()
	defer s.Stop()
	c, _ := Dial(path)
	defer c.Close()
	ctx := context.Background()
	for name, run := range map[string]func() error{
		"dockerfile": func() error { _, err := c.BuildImage(ctx, "t:1", "FROM x\nADD x /y\n", nil); return err },
		"context": func() error {
			dir := t.TempDir()
			_ = os.WriteFile(filepath.Join(dir, "hello.txt"), []byte("hi"), 0o644)
			_, err := c.BuildImage(ctx, "t:1", "FROM x\nADD x /y\n", &BuildOptions{Context: dir})
			return err
		},
	} {
		var e *Error
		if err := run(); !errors.As(err, &e) || e.Reason != "invalid_argument" || e.Detail != "line 2: ADD is not supported" {
			t.Errorf("%s: %v %+v", name, err, e)
		}
	}
}
