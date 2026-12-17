package nestlet

import (
	"context"
	"errors"
	"net"
	"path/filepath"
	"sync"
	"testing"

	"google.golang.org/genproto/googleapis/rpc/errdetails"
	"google.golang.org/grpc"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/status"

	"github.com/Luqueee/nestlet/sdks/go/wire"
)

// forwardHost serves what a start with a forward needs and keeps the requests it saw.
type forwardHost struct {
	wire.UnimplementedMachinesServiceServer
	caps     *wire.NegotiateCapabilitiesResponse
	mu       sync.Mutex
	requests []*wire.CreateMachineRequest
	stopped  bool
}

func (h *forwardHost) NegotiateCapabilities(context.Context, *wire.NegotiateCapabilitiesRequest) (*wire.NegotiateCapabilitiesResponse, error) {
	return h.caps, nil
}

func (h *forwardHost) CreateMachine(_ context.Context, r *wire.CreateMachineRequest) (*wire.Machine, error) {
	h.mu.Lock()
	defer h.mu.Unlock()
	h.requests = append(h.requests, r)
	reason := ""
	code := codes.FailedPrecondition
	metadata := map[string]string(nil)
	if r.GuestTcpPort != 0 && (r.Nat == nil || r.Network != nil) {
		code, reason = codes.InvalidArgument, "invalid_argument"
	} else if r.GuestTcpPort > 65535 {
		code, reason = codes.InvalidArgument, "invalid_argument"
	} else if r.GuestTcpPort != 0 && !h.caps.TcpForward {
		reason, metadata = "unsupported_capability", map[string]string{"capability": "tcp_forward"}
	} else if r.Nat != nil && !h.caps.NatNetwork {
		reason = "network_unavailable"
	}
	if reason != "" {
		st, err := status.New(code, reason).WithDetails(&errdetails.ErrorInfo{Reason: reason, Metadata: metadata})
		if err != nil {
			return nil, err
		}
		return nil, st.Err()
	}
	machine := h.machine()
	if r.GuestTcpPort == 0 {
		machine.Forward = nil
	}
	return machine, nil
}

// machine is what the host says now: the endpoint only while the machine runs.
func (h *forwardHost) machine() *wire.Machine {
	m := &wire.Machine{MachineId: "m1", State: wire.MachineState_MACHINE_STATE_RUNNING}
	if h.stopped {
		m.State = wire.MachineState_MACHINE_STATE_STOPPED
		return m
	}
	m.Forward = &wire.TcpEndpoint{Address: "127.0.0.1", Port: 40123, GuestTcpPort: 8080}
	return m
}

func (h *forwardHost) GetMachine(context.Context, *wire.GetMachineRequest) (*wire.Machine, error) {
	h.mu.Lock()
	defer h.mu.Unlock()
	return h.machine(), nil
}

func (h *forwardHost) StopMachine(context.Context, *wire.StopMachineRequest) (*wire.Machine, error) {
	h.mu.Lock()
	defer h.mu.Unlock()
	h.stopped = true
	return h.machine(), nil
}

func (h *forwardHost) RestartMachine(context.Context, *wire.RestartMachineRequest) (*wire.Machine, error) {
	h.mu.Lock()
	defer h.mu.Unlock()
	h.stopped = false
	return h.machine(), nil
}

func (h *forwardHost) OwnMachine(_ *wire.OwnMachineRequest, s grpc.ServerStreamingServer[wire.Machine]) error {
	<-s.Context().Done()
	return nil
}

func (h *forwardHost) DeleteMachine(_ context.Context, r *wire.DeleteMachineRequest) (*wire.Machine, error) {
	return &wire.Machine{MachineId: r.GetMachineId(), State: wire.MachineState_MACHINE_STATE_DESTROYED}, nil
}

func serveForward(t *testing.T, h wire.MachinesServiceServer) *Client {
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

func offering(forward bool) *forwardHost {
	return &forwardHost{caps: &wire.NegotiateCapabilitiesResponse{
		SystemDisks: true, Images: true, HostId: "host-a", BridgeNetwork: true, Bridges: []string{"br0"},
		NatNetwork: true, TcpForward: forward,
	}}
}

func configProblem(t *testing.T, err error, field string) {
	t.Helper()
	var config *ConfigError
	if !errors.As(err, &config) || config.Field != field {
		t.Fatalf("want a ConfigError on %q, got %v", field, err)
	}
}

func TestForwardReachesTheWireWithNATAndTheEndpointFollowsTheState(t *testing.T) {
	h := offering(true)
	c := serveForward(t, h)
	ctx := context.Background()
	m, err := c.Builder("web").System(DiskID("base")).Network(NAT()).Forward(8080).Start(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if r := h.requests[0]; r.GetGuestTcpPort() != 8080 || r.GetNat() == nil || r.GetNetwork() != nil {
		t.Fatalf("request: %v", r)
	}
	if f := m.Forward(); f == nil || f.Address != "127.0.0.1" || f.Port != 40123 || f.GuestPort != 8080 {
		t.Fatalf("endpoint: %+v", f)
	}
	if err := m.Refresh(ctx); err != nil || m.Forward() == nil {
		t.Fatalf("refresh of a running machine lost the endpoint: %v", err)
	}
	if err := m.Stop(ctx); err != nil {
		t.Fatal(err)
	}
	if m.Forward() != nil {
		t.Fatal("a stopped machine kept its endpoint")
	}
	if err := m.Refresh(ctx); err != nil || m.Forward() != nil {
		t.Fatalf("refresh of a stopped machine brought the endpoint back: %v", err)
	}
	// The host rebinds the same endpoint on restart and the handle reports it again.
	if err := m.Restart(ctx, nil); err != nil {
		t.Fatal(err)
	}
	if f := m.Forward(); f == nil || f.Port != 40123 {
		t.Fatalf("a restarted machine lost its endpoint: %+v", f)
	}
}

func TestForwardNeedsNATAndAValidPort(t *testing.T) {
	h := offering(true)
	c := serveForward(t, h)
	ctx := context.Background()
	bridge, err := Bridge("br0").DHCP()
	if err != nil {
		t.Fatal(err)
	}
	_, err = c.Builder("").System(DiskID("base")).Forward(80).Start(ctx)
	if ReasonOf(err) != "invalid_argument" {
		t.Fatalf("forward without NAT: %v", err)
	}
	_, err = c.Builder("").System(DiskID("base")).Network(bridge).Forward(80).Start(ctx)
	if ReasonOf(err) != "invalid_argument" {
		t.Fatalf("forward with bridge: %v", err)
	}
	_, err = c.Builder("").System(DiskID("base")).Network(NAT()).Forward(65536).Start(ctx)
	if ReasonOf(err) != "invalid_argument" {
		t.Fatalf("out-of-range port: %v", err)
	}
	m, err := c.Builder("").System(DiskID("base")).Forward(0).Start(ctx)
	if err != nil || m.Forward() != nil {
		t.Fatalf("zero means no forward: machine=%v err=%v", m, err)
	}
	if len(h.requests) != 4 {
		t.Fatalf("%d requests were sent, want three refusals and one start", len(h.requests))
	}
}

func TestAHostWithoutForwardingRefusesTheRequest(t *testing.T) {
	h := offering(false)
	c := serveForward(t, h)
	ctx := context.Background()
	_, err := c.Builder("").System(DiskID("base")).Network(NAT()).Forward(80).Start(ctx)
	var failure *Error
	if !errors.As(err, &failure) || failure.Kind != KindUnsupportedCapability || failure.Code != codes.FailedPrecondition {
		t.Fatalf("got %v", err)
	}
	// The host supplies the reason and the capability it lacks.
	if failure.Reason != "unsupported_capability" || failure.Metadata["capability"] != "tcp_forward" {
		t.Fatalf("reason %q, metadata %v", failure.Reason, failure.Metadata)
	}
	if len(h.requests) != 1 {
		t.Fatal("the forward request did not reach the host")
	}
	if _, err := c.Builder("").System(DiskID("base")).Network(NAT()).Start(ctx); err != nil {
		t.Fatalf("NAT alone needs no forward capability: %v", err)
	}
}

func TestAnImageMachineTakesNATAndAForwardButNoBridgeAndIsOfflineByDefault(t *testing.T) {
	h := offering(true)
	c := serveForward(t, h)
	ctx := context.Background()
	if _, err := c.Builder("").Image(ImageName("app:1")).Start(ctx); err != nil {
		t.Fatal(err)
	}
	if _, err := c.Builder("").Image(ImageName("app:1")).Network(NAT()).Forward(8080).Start(ctx); err != nil {
		t.Fatal(err)
	}
	plain, forwarded := h.requests[0], h.requests[1]
	if plain.GetNat() != nil || plain.GetNetwork() != nil || plain.GetGuestTcpPort() != 0 {
		t.Fatalf("the default image machine asked for a network: %v", plain)
	}
	if forwarded.GetNat() == nil || forwarded.GetGuestTcpPort() != 8080 || forwarded.GetImage() == nil {
		t.Fatalf("request: %v", forwarded)
	}
	bridge, err := Bridge("br0").DHCP()
	if err != nil {
		t.Fatal(err)
	}
	_, err = c.Builder("").Image(ImageName("app:1")).Network(bridge).Start(ctx)
	configProblem(t, err, "network")
	if len(h.requests) != 2 {
		t.Fatal("a refused plan reached the host")
	}
}

// The host refuses forwarding before it plans a network; NAT alone gets a network error.
func TestAHostWithoutNATRefusesAForwardForTheForwardCapability(t *testing.T) {
	h := &forwardHost{caps: &wire.NegotiateCapabilitiesResponse{SystemDisks: true, HostId: "host-a"}}
	c := serveForward(t, h)
	ctx := context.Background()
	_, err := c.Builder("").System(DiskID("base")).Network(NAT()).Forward(80).Start(ctx)
	var failure *Error
	if !errors.As(err, &failure) || failure.Kind != KindUnsupportedCapability || failure.Reason != "unsupported_capability" || failure.Metadata["capability"] != "tcp_forward" {
		t.Fatalf("got %+v", failure)
	}
	_, err = c.Builder("").System(DiskID("base")).Network(NAT()).Start(ctx)
	if !errors.As(err, &failure) || failure.Kind != KindNetworkUnavailable || len(failure.Metadata) != 0 {
		t.Fatalf("NAT alone: got %+v", failure)
	}
	if len(h.requests) != 2 {
		t.Fatal("the requests did not reach the host")
	}
}
