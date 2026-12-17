// Package fakehost is a fake gRPC machines host for the Go SDK tests. It does not import the SDK, so
// tests inside package nestlet can use it as well as the black-box ones.
package fakehost

import (
	"context"
	"sync"

	"google.golang.org/genproto/googleapis/rpc/errdetails"
	"google.golang.org/grpc"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/status"

	"github.com/Luqueee/nestlet/sdks/go/wire"
)

// Forward serves what a start with a forward needs and keeps the requests it saw.
type Forward struct {
	wire.UnimplementedMachinesServiceServer
	Caps     *wire.NegotiateCapabilitiesResponse
	mu       sync.Mutex
	Requests []*wire.CreateMachineRequest
	stopped  bool
}

func (h *Forward) NegotiateCapabilities(context.Context, *wire.NegotiateCapabilitiesRequest) (*wire.NegotiateCapabilitiesResponse, error) {
	return h.Caps, nil
}

func (h *Forward) CreateMachine(_ context.Context, r *wire.CreateMachineRequest) (*wire.Machine, error) {
	h.mu.Lock()
	defer h.mu.Unlock()
	h.Requests = append(h.Requests, r)
	reason := ""
	code := codes.FailedPrecondition
	metadata := map[string]string(nil)
	if r.GuestTcpPort != 0 && (r.Nat == nil || r.Network != nil) {
		code, reason = codes.InvalidArgument, "invalid_argument"
	} else if r.GuestTcpPort > 65535 {
		code, reason = codes.InvalidArgument, "invalid_argument"
	} else if r.GuestTcpPort != 0 && !h.Caps.TcpForward {
		reason, metadata = "unsupported_capability", map[string]string{"capability": "tcp_forward"}
	} else if r.Nat != nil && !h.Caps.NatNetwork {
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
func (h *Forward) machine() *wire.Machine {
	m := &wire.Machine{MachineId: "m1", State: wire.MachineState_MACHINE_STATE_RUNNING}
	if h.stopped {
		m.State = wire.MachineState_MACHINE_STATE_STOPPED
		return m
	}
	m.Forward = &wire.TcpEndpoint{Address: "127.0.0.1", Port: 40123, GuestTcpPort: 8080}
	return m
}

func (h *Forward) GetMachine(context.Context, *wire.GetMachineRequest) (*wire.Machine, error) {
	h.mu.Lock()
	defer h.mu.Unlock()
	return h.machine(), nil
}

func (h *Forward) StopMachine(context.Context, *wire.StopMachineRequest) (*wire.Machine, error) {
	h.mu.Lock()
	defer h.mu.Unlock()
	h.stopped = true
	return h.machine(), nil
}

func (h *Forward) RestartMachine(context.Context, *wire.RestartMachineRequest) (*wire.Machine, error) {
	h.mu.Lock()
	defer h.mu.Unlock()
	h.stopped = false
	return h.machine(), nil
}

func (h *Forward) OwnMachine(_ *wire.OwnMachineRequest, s grpc.ServerStreamingServer[wire.Machine]) error {
	<-s.Context().Done()
	return nil
}

func (h *Forward) DeleteMachine(_ context.Context, r *wire.DeleteMachineRequest) (*wire.Machine, error) {
	return &wire.Machine{MachineId: r.GetMachineId(), State: wire.MachineState_MACHINE_STATE_DESTROYED}, nil
}

// Offering is a Forward whose host offers every network mode, and TCP forwarding when forward is true.
func Offering(forward bool) *Forward {
	return &Forward{Caps: &wire.NegotiateCapabilitiesResponse{
		SystemDisks: true, Images: true, HostId: "host-a", BridgeNetwork: true, Bridges: []string{"br0"},
		NatNetwork: true, TcpForward: forward,
	}}
}
