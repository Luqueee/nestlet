package unit

import (
	"github.com/Luqueee/nestlet/sdks/go/src"

	"context"
	"fmt"
	"net"
	"path/filepath"
	"testing"

	"google.golang.org/grpc"

	"github.com/Luqueee/nestlet/sdks/go/wire"
)

// lister serves ListImages from `pages`, keyed by the page token of the request, and records the
// tokens it was asked with.
type lister struct {
	wire.UnimplementedMachinesServiceServer
	pages map[string]*wire.ListImagesResponse
	asked []string
}

func (l *lister) NegotiateCapabilities(context.Context, *wire.NegotiateCapabilitiesRequest) (*wire.NegotiateCapabilitiesResponse, error) {
	return &wire.NegotiateCapabilitiesResponse{Images: true, HostId: "h"}, nil
}

func (l *lister) ListImages(_ context.Context, r *wire.ListImagesRequest) (*wire.ListImagesResponse, error) {
	l.asked = append(l.asked, r.GetPageToken())
	return l.pages[r.GetPageToken()], nil
}

func image(n int) *wire.Image {
	return &wire.Image{HostId: "h", Digest: fmt.Sprintf("sha256:%064x", n)}
}

func listClient(t *testing.T, l *lister) *nestlet.Client {
	t.Helper()
	path := filepath.Join(t.TempDir(), "s.sock")
	lis, err := net.Listen("unix", path)
	if err != nil {
		t.Fatal(err)
	}
	s := grpc.NewServer()
	wire.RegisterMachinesServiceServer(s, l)
	go func() { _ = s.Serve(lis) }()
	t.Cleanup(s.Stop)
	c, err := nestlet.Dial(path)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = c.Close() })
	return c
}

func TestListImagesFollowsEveryPageInOrder(t *testing.T) {
	l := &lister{pages: map[string]*wire.ListImagesResponse{
		"":  {Images: []*wire.Image{image(1), image(2)}, NextPageToken: "a"},
		"a": {Images: []*wire.Image{image(3)}, NextPageToken: "b"},
		"b": {Images: []*wire.Image{}, NextPageToken: "c"}, // an empty page is not the end
		"c": {Images: []*wire.Image{image(4)}},
	}}
	got, err := listClient(t, l).ListImages(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	if len(got) != 4 || got[0].Digest != image(1).Digest || got[3].Digest != image(4).Digest {
		t.Fatalf("got %+v", got)
	}
	if fmt.Sprint(l.asked) != "[ a b c]" {
		t.Fatalf("asked %q", l.asked)
	}
}

func TestListImagesStopsWhenAHostRepeatsATokenForever(t *testing.T) {
	l := &lister{pages: map[string]*wire.ListImagesResponse{
		"":  {Images: []*wire.Image{image(1)}, NextPageToken: "a"},
		"a": {Images: []*wire.Image{image(2)}, NextPageToken: "b"},
		"b": {Images: []*wire.Image{image(3)}, NextPageToken: "a"},
	}}
	if _, err := listClient(t, l).ListImages(context.Background()); err == nil {
		t.Fatal("a cycle of tokens was followed forever or accepted")
	}
	if len(l.asked) != 3 {
		t.Fatalf("asked %q", l.asked)
	}
}
