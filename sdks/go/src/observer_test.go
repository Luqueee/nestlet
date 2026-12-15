package nestlet

import (
	"context"
	"errors"
	"testing"
	"time"

	"google.golang.org/grpc"

	"github.com/Luqueee/nestlet/sdks/go/internal/wire"
)

// ownerHost counts the owner streams opened and holds each until its client cancels it.
func ownerHost(opened *chan string, ended chan struct{}, inspect func() *wire.Machine) *host {
	return &host{
		inspect: inspect,
		own: func(r *wire.OwnMachineRequest, s grpc.ServerStreamingServer[wire.Machine]) error {
			*opened <- r.GetMachineId()
			<-s.Context().Done()
			ended <- struct{}{}
			return nil
		},
	}
}

func TestOpenMachineObservesWithoutOwning(t *testing.T) {
	opened := make(chan string, 1)
	h := ownerHost(&opened, make(chan struct{}, 1), func() *wire.Machine { return running("m-7") })
	c := serve(t, h)
	o, err := c.OpenMachine(context.Background(), "m-7")
	if err != nil {
		t.Fatal(err)
	}
	if o.ID() != "m-7" || o.State() != MachineStateRunning {
		t.Fatalf("observer: %s %s", o.ID(), o.State())
	}
	select {
	case <-opened:
		t.Fatal("an observer opened an owner stream")
	case <-time.After(200 * time.Millisecond):
	}
	if err := c.Close(); err != nil {
		t.Fatal(err)
	}
	if n := h.deletes.Load(); n != 0 {
		t.Fatalf("closing the client destroyed %d machines the observer was looking at", n)
	}
}

func TestOpenMachineUnknownAndRefreshOfAGoneMachine(t *testing.T) {
	var gone bool
	c := serve(t, &host{inspect: func() *wire.Machine {
		if gone {
			return nil
		}
		return running("m-1")
	}})
	ctx := context.Background()
	o, err := c.OpenMachine(ctx, "m-1")
	if err != nil {
		t.Fatal(err)
	}
	gone = true
	var e *Error
	if err := o.Refresh(ctx); !errors.As(err, &e) || e.Kind != KindNotFound {
		t.Fatalf("refresh of a gone machine: %v", err)
	}
	if _, err := c.OpenMachine(ctx, "m-2"); !errors.As(err, &e) || e.Kind != KindNotFound {
		t.Fatalf("open of an unknown id: %v", err)
	}
}

func TestAbandonLeavesTheMachineToTheHost(t *testing.T) {
	opened, ended := make(chan string, 2), make(chan struct{}, 2)
	h := ownerHost(&opened, ended, func() *wire.Machine { return running("m-1") })
	c := serve(t, h)
	kept := c.adopt(&MachineReply{ID: "m-1", State: MachineStateRunning}, nil)
	<-opened
	kept.Abandon()
	select {
	case <-ended:
	case <-time.After(5 * time.Second):
		t.Fatal("abandoning left the owner stream open")
	}
	// The host has not reclaimed it: the handle still answers.
	if err := kept.Refresh(context.Background()); err != nil {
		t.Fatal(err)
	}
	if err := c.Close(); err != nil {
		t.Fatal(err)
	}
	if n := h.deletes.Load(); n != 0 {
		t.Fatalf("closing the client destroyed an abandoned machine (%d deletes)", n)
	}
}

func TestClientCloseDestroysAMachineThatWasNotAbandoned(t *testing.T) {
	opened := make(chan string, 1)
	h := ownerHost(&opened, make(chan struct{}, 1), func() *wire.Machine { return running("m-1") })
	c := serve(t, h)
	c.adopt(&MachineReply{ID: "m-1", State: MachineStateRunning}, nil)
	<-opened
	if err := c.Close(); err != nil {
		t.Fatal(err)
	}
	if n := h.deletes.Load(); n != 1 {
		t.Fatalf("deletes=%d", n)
	}
}
