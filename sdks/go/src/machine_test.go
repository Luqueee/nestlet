package nestlet

import (
	"context"
	"errors"
	"net"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"google.golang.org/genproto/googleapis/rpc/errdetails"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/status"
	"google.golang.org/protobuf/types/known/timestamppb"

	"google.golang.org/grpc"

	"github.com/Luqueee/nestlet/sdks/go/wire"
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
	unobserved := &MachineNetwork{State: NetworkStateUnknown, Mode: "dhcp", Mac: "m"}
	m.observe(unobserved, false) // a status without an observation (no guest to ask) replaces any
	if m.Network() != unobserved || m.IP() != "" {
		t.Fatal("a status without an observation did not replace the last one")
	}
	m.observe(configured(300), false)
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

type imagePolicyHost struct {
	wire.UnimplementedMachinesServiceServer
	requests chan *wire.InspectImageRequest
}

func (h *imagePolicyHost) NegotiateCapabilities(context.Context, *wire.NegotiateCapabilitiesRequest) (*wire.NegotiateCapabilitiesResponse, error) {
	return &wire.NegotiateCapabilitiesResponse{Images: true, HostId: "local"}, nil
}

func (h *imagePolicyHost) InspectImage(_ context.Context, req *wire.InspectImageRequest) (*wire.InspectImageResponse, error) {
	h.requests <- req
	st, err := status.New(codes.NotFound, "unknown image").WithDetails(&errdetails.ErrorInfo{Reason: "not_found"})
	if err != nil {
		return nil, err
	}
	return nil, st.Err()
}

func TestForeignImageIsResolvedByTheHost(t *testing.T) {
	path := filepath.Join(t.TempDir(), "s.sock")
	lis, err := net.Listen("unix", path)
	if err != nil {
		t.Fatal(err)
	}
	server := grpc.NewServer()
	host := &imagePolicyHost{requests: make(chan *wire.InspectImageRequest, 1)}
	wire.RegisterMachinesServiceServer(server, host)
	go func() { _ = server.Serve(lis) }()
	defer server.Stop()
	client, err := Dial(path)
	if err != nil {
		t.Fatal(err)
	}
	defer client.Close()
	image := &Image{HostID: "foreign", Digest: "sha256:" + strings.Repeat("a", 64)}
	_, err = client.InspectImage(context.Background(), image)
	if ReasonOf(err) != "not_found" {
		t.Fatalf("host refusal: %v", err)
	}
	select {
	case req := <-host.requests:
		if req.HostId != image.HostID || req.Reference != image.Digest {
			t.Fatalf("image reference: %+v", req)
		}
	default:
		t.Fatal("foreign handle was not sent to the host")
	}
}

type resourceHost struct {
	wire.UnimplementedMachinesServiceServer
	requests   chan *wire.CreateMachineRequest
	imagesOnly bool
}

func (h *resourceHost) NegotiateCapabilities(context.Context, *wire.NegotiateCapabilitiesRequest) (*wire.NegotiateCapabilitiesResponse, error) {
	return &wire.NegotiateCapabilitiesResponse{SystemDisks: !h.imagesOnly, Images: h.imagesOnly, HostId: "h1"}, nil
}

func (h *resourceHost) CreateMachine(_ context.Context, req *wire.CreateMachineRequest) (*wire.Machine, error) {
	h.requests <- req
	if req.Cpus != nil && *req.Cpus == 0 || req.MemoryMib != nil && *req.MemoryMib == 0 {
		st, err := status.New(codes.InvalidArgument, "zero resources").WithDetails(&errdetails.ErrorInfo{Reason: "invalid_argument"})
		if err != nil {
			return nil, err
		}
		return nil, st.Err()
	}
	return &wire.Machine{MachineId: req.RequestId, State: wire.MachineState_MACHINE_STATE_RUNNING}, nil
}

func (h *resourceHost) OwnMachine(_ *wire.OwnMachineRequest, stream grpc.ServerStreamingServer[wire.Machine]) error {
	<-stream.Context().Done()
	return nil
}

func (h *resourceHost) DeleteMachine(_ context.Context, req *wire.DeleteMachineRequest) (*wire.Machine, error) {
	return &wire.Machine{MachineId: req.MachineId, State: wire.MachineState_MACHINE_STATE_DESTROYED}, nil
}

func TestResourcePresenceReachesHost(t *testing.T) {
	path := filepath.Join(t.TempDir(), "s.sock")
	lis, err := net.Listen("unix", path)
	if err != nil {
		t.Fatal(err)
	}
	server := grpc.NewServer()
	host := &resourceHost{requests: make(chan *wire.CreateMachineRequest, 4)}
	wire.RegisterMachinesServiceServer(server, host)
	go func() { _ = server.Serve(lis) }()
	defer server.Stop()
	client, err := Dial(path)
	if err != nil {
		t.Fatal(err)
	}
	defer client.Close()
	ctx := context.Background()
	builder := func() *MachineBuilder { return client.Builder("").System(DiskID("base")) }
	if _, err := builder().Start(ctx); err != nil {
		t.Fatal(err)
	}
	if req := <-host.requests; req.Cpus != nil || req.MemoryMib != nil {
		t.Fatalf("omitted resources: %+v", req)
	}
	if _, err := builder().Cpus(3).Start(ctx); err != nil {
		t.Fatal(err)
	}
	if req := <-host.requests; req.Cpus == nil || *req.Cpus != 3 || req.MemoryMib != nil {
		t.Fatalf("mixed resources: %+v", req)
	}
	for name, b := range map[string]*MachineBuilder{
		"cpus": builder().Cpus(0), "memory": builder().MemoryMiB(0),
	} {
		if _, err := b.Start(ctx); ReasonOf(err) != "invalid_argument" {
			t.Errorf("%s: host refusal: %v", name, err)
		}
		select {
		case req := <-host.requests:
			if name == "cpus" && (req.Cpus == nil || *req.Cpus != 0) ||
				name == "memory" && (req.MemoryMib == nil || *req.MemoryMib != 0) {
				t.Errorf("%s: explicit zero missing: %+v", name, req)
			}
		default:
			t.Errorf("%s: request did not reach host", name)
		}
	}
}

func TestAHostWithoutSystemDisksStartsItsImages(t *testing.T) {
	path := filepath.Join(t.TempDir(), "s.sock")
	lis, err := net.Listen("unix", path)
	if err != nil {
		t.Fatal(err)
	}
	server := grpc.NewServer()
	host := &resourceHost{requests: make(chan *wire.CreateMachineRequest, 4), imagesOnly: true}
	wire.RegisterMachinesServiceServer(server, host)
	go func() { _ = server.Serve(lis) }()
	defer server.Stop()
	client, err := Dial(path)
	if err != nil {
		t.Fatal(err)
	}
	defer client.Close()
	ctx := context.Background()
	if _, err := client.Builder("").Image(ImageName("web")).Start(ctx); err != nil {
		t.Fatal(err)
	}
	for name, b := range map[string]*MachineBuilder{
		"system": client.Builder("").System(DiskID("base")), "snapshot": client.Builder("").Snapshot(SnapshotName("s")),
	} {
		if _, err := b.Start(ctx); ReasonOf(err) != "failed_precondition" {
			t.Errorf("%s: %v", name, err)
		}
	}
	if sent := len(host.requests); sent != 1 {
		t.Errorf("%d requests reached the host, want one", sent)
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
