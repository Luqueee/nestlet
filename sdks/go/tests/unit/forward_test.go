package unit

import (
	"github.com/Luqueee/nestlet/sdks/go/src"

	"context"
	"errors"
	"net"
	"path/filepath"
	"testing"

	"google.golang.org/grpc"
	"google.golang.org/grpc/codes"

	"github.com/Luqueee/nestlet/sdks/go/tests/fakehost"
	"github.com/Luqueee/nestlet/sdks/go/wire"
)

func serveForward(t *testing.T, h wire.MachinesServiceServer) *nestlet.Client {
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
	c, err := nestlet.Dial(path)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = c.Close() })
	return c
}

func configProblem(t *testing.T, err error, field string) {
	t.Helper()
	var config *nestlet.ConfigError
	if !errors.As(err, &config) || config.Field != field {
		t.Fatalf("want a nestlet.ConfigError on %q, got %v", field, err)
	}
}

func TestForwardReachesTheWireWithNATAndTheEndpointFollowsTheState(t *testing.T) {
	h := fakehost.Offering(true)
	c := serveForward(t, h)
	ctx := context.Background()
	m, err := c.Builder("web").System(nestlet.DiskID("base")).Network(nestlet.NAT()).Forward(8080).Start(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if r := h.Requests[0]; r.GetGuestTcpPort() != 8080 || r.GetNat() == nil || r.GetNetwork() != nil {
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
	h := fakehost.Offering(true)
	c := serveForward(t, h)
	ctx := context.Background()
	bridge, err := nestlet.Bridge("br0").DHCP()
	if err != nil {
		t.Fatal(err)
	}
	_, err = c.Builder("").System(nestlet.DiskID("base")).Forward(80).Start(ctx)
	if nestlet.ReasonOf(err) != "invalid_argument" {
		t.Fatalf("forward without NAT: %v", err)
	}
	_, err = c.Builder("").System(nestlet.DiskID("base")).Network(bridge).Forward(80).Start(ctx)
	if nestlet.ReasonOf(err) != "invalid_argument" {
		t.Fatalf("forward with bridge: %v", err)
	}
	_, err = c.Builder("").System(nestlet.DiskID("base")).Network(nestlet.NAT()).Forward(65536).Start(ctx)
	if nestlet.ReasonOf(err) != "invalid_argument" {
		t.Fatalf("out-of-range port: %v", err)
	}
	m, err := c.Builder("").System(nestlet.DiskID("base")).Forward(0).Start(ctx)
	if err != nil || m.Forward() != nil {
		t.Fatalf("zero means no forward: machine=%v err=%v", m, err)
	}
	if len(h.Requests) != 4 {
		t.Fatalf("%d requests were sent, want three refusals and one start", len(h.Requests))
	}
}

func TestAHostWithoutForwardingRefusesTheRequest(t *testing.T) {
	h := fakehost.Offering(false)
	c := serveForward(t, h)
	ctx := context.Background()
	_, err := c.Builder("").System(nestlet.DiskID("base")).Network(nestlet.NAT()).Forward(80).Start(ctx)
	var failure *nestlet.Error
	if !errors.As(err, &failure) || failure.Kind != nestlet.KindUnsupportedCapability || failure.Code != codes.FailedPrecondition {
		t.Fatalf("got %v", err)
	}
	// The host supplies the reason and the capability it lacks.
	if failure.Reason != "unsupported_capability" || failure.Metadata["capability"] != "tcp_forward" {
		t.Fatalf("reason %q, metadata %v", failure.Reason, failure.Metadata)
	}
	if len(h.Requests) != 1 {
		t.Fatal("the forward request did not reach the host")
	}
	if _, err := c.Builder("").System(nestlet.DiskID("base")).Network(nestlet.NAT()).Start(ctx); err != nil {
		t.Fatalf("NAT alone needs no forward capability: %v", err)
	}
}

func TestAnImageMachineTakesNATAndAForwardButNoBridgeAndIsOfflineByDefault(t *testing.T) {
	h := fakehost.Offering(true)
	c := serveForward(t, h)
	ctx := context.Background()
	if _, err := c.Builder("").Image(nestlet.ImageName("app:1")).Start(ctx); err != nil {
		t.Fatal(err)
	}
	if _, err := c.Builder("").Image(nestlet.ImageName("app:1")).Network(nestlet.NAT()).Forward(8080).Start(ctx); err != nil {
		t.Fatal(err)
	}
	plain, forwarded := h.Requests[0], h.Requests[1]
	if plain.GetNat() != nil || plain.GetNetwork() != nil || plain.GetGuestTcpPort() != 0 {
		t.Fatalf("the default image machine asked for a network: %v", plain)
	}
	if forwarded.GetNat() == nil || forwarded.GetGuestTcpPort() != 8080 || forwarded.GetImage() == nil {
		t.Fatalf("request: %v", forwarded)
	}
}

// The host refuses forwarding before it plans a network; nestlet.NAT alone gets a network error.
func TestAHostWithoutNATRefusesAForwardForTheForwardCapability(t *testing.T) {
	h := &fakehost.Forward{Caps: &wire.NegotiateCapabilitiesResponse{SystemDisks: true, HostId: "host-a"}}
	c := serveForward(t, h)
	ctx := context.Background()
	_, err := c.Builder("").System(nestlet.DiskID("base")).Network(nestlet.NAT()).Forward(80).Start(ctx)
	var failure *nestlet.Error
	if !errors.As(err, &failure) || failure.Kind != nestlet.KindUnsupportedCapability || failure.Reason != "unsupported_capability" || failure.Metadata["capability"] != "tcp_forward" {
		t.Fatalf("got %+v", failure)
	}
	_, err = c.Builder("").System(nestlet.DiskID("base")).Network(nestlet.NAT()).Start(ctx)
	if !errors.As(err, &failure) || failure.Kind != nestlet.KindNetworkUnavailable || len(failure.Metadata) != 0 {
		t.Fatalf("NAT alone: got %+v", failure)
	}
	if len(h.Requests) != 2 {
		t.Fatal("the requests did not reach the host")
	}
}
