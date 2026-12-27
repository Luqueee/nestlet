// Package nestlet starts disposable Linux virtual machines from Go and runs commands in them.
//
// [Start] boots a machine from an OCI image on an in-process runtime, which needs Linux x86-64,
// cgo and read and write access to /dev/kvm. [Dial] connects to a host that is already running;
// an Apple Silicon Mac needs one. A machine has no network unless its builder asks for one. It
// runs until [Machine.Destroy] or until its client closes.
//
// The package is experimental and gives no security guarantee for untrusted code. Guides and the
// platform matrix are at https://luqueee.dev/docs/nestlet/go/.
package nestlet

// The models are generated from the API description (the `*_gen.go` files); this file and its
// siblings are the runtime they run on.

import (
	"context"
	"errors"
	"io"
	"sync"
	"time"

	"google.golang.org/grpc"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/credentials/insecure"

	"github.com/Luqueee/nestlet/sdks/go/wire"
)

// cleanup bounds how long Close waits for the machines it destroys.
const cleanup = 30 * time.Second

// Client talks to one host. It is safe for concurrent use. Close it: that destroys the machines
// it still holds.
type Client struct {
	conn clientConnection
	wire wire.MachinesServiceClient
	// stop ends the host this client launched; nil for a host it did not start.
	stop func() error

	negotiated memo[HostCapabilities]

	// owners ends the owner streams of the machines when the client closes.
	owners context.Context
	closed context.CancelFunc

	mu        sync.Mutex
	machines  map[*Machine]struct{}
	done      bool
	closeDone chan struct{}
	closeErr  error
}

// Dial connects to a host listening on the Unix socket at path.
func Dial(path string) (*Client, error) { return connect("unix:"+path, nil) }

// DialTCP connects to a host listening on a TCP address, without TLS or credentials. The host
// itself serves only a Unix socket, so this is for a tunnel or forwarder in front of it that the
// caller trusts: anyone who can reach that address controls every machine (the host's peer check
// only sees the forwarder). Prefer Dial.
func DialTCP(address string) (*Client, error) { return connect(address, nil) }

type clientConnection interface {
	grpc.ClientConnInterface
	io.Closer
}

func connect(target string, stop func() error) (*Client, error) {
	conn, err := grpc.NewClient(target, grpc.WithTransportCredentials(insecure.NewCredentials()))
	if err != nil {
		return nil, err
	}
	return newClient(conn, stop), nil
}

func newClient(conn clientConnection, stop func() error) *Client {
	owners, closed := context.WithCancel(context.Background())
	return &Client{
		conn: conn, wire: wire.NewMachinesServiceClient(conn), stop: stop,
		owners: owners, closed: closed, machines: map[*Machine]struct{}{}, closeDone: make(chan struct{}),
	}
}

// Close destroys the machines the client still holds, then closes the connection and stops the
// host it launched. The host destroys any machine that remains once its owner is gone.
func (c *Client) Close() error {
	c.mu.Lock()
	if c.done {
		done := c.closeDone
		c.mu.Unlock()
		<-done
		return c.closeErr
	}
	c.done = true
	live := make([]*Machine, 0, len(c.machines))
	for m := range c.machines {
		live = append(live, m)
	}
	c.mu.Unlock()
	c.closed()
	ctx, cancel := context.WithTimeout(context.Background(), cleanup)
	defer cancel()
	var errs []error
	for _, m := range live {
		errs = append(errs, m.Destroy(ctx))
	}
	errs = append(errs, c.conn.Close())
	if c.stop != nil {
		errs = append(errs, c.stop())
	}
	err := errors.Join(errs...)
	c.mu.Lock()
	c.closeErr = err
	close(c.closeDone)
	c.mu.Unlock()
	return err
}

// gate refuses an operation the host does not offer, before any request: the failed-precondition
// the host itself would answer with (or `refusal`, when the operation has a kind of its own).
func (c *Client) gate(ctx context.Context, operation string, offered func(*HostCapabilities) bool, refusal ErrorKind) (*HostCapabilities, error) {
	capabilities, err := c.Negotiate(ctx)
	if err != nil {
		return nil, err
	}
	if !offered(capabilities) {
		if refusal == "" {
			refusal = KindFailedPrecondition
		}
		return nil, refuse(operation, codes.FailedPrecondition, refusal)
	}
	return capabilities, nil
}

// adopt makes the handle of a machine the host answered with and starts keeping it alive.
func (c *Client) adopt(reply *MachineReply, report *RestoreReport) *Machine {
	return c.adoptMode(reply, report, wire.OwnershipMode_OWNERSHIP_MODE_UNSPECIFIED)
}

// adoptMode makes the handle for the ownership the machine was created with: a lease keeps no owner stream
// and a detached machine is neither kept alive nor destroyed by Close.
func (c *Client) adoptMode(reply *MachineReply, report *RestoreReport, mode wire.OwnershipMode) *Machine {
	m := c.handle(reply, report)
	if m.state == MachineStateDestroyed {
		return m
	}
	c.mu.Lock()
	defer c.mu.Unlock()
	if !c.done && mode != wire.OwnershipMode_OWNERSHIP_MODE_DETACHED {
		c.machines[m] = struct{}{}
		if mode != wire.OwnershipMode_OWNERSHIP_MODE_LEASE {
			m.keepAlive(c.owners)
		}
	}
	return m
}

// handle is the machine as the host answered, owning nothing yet.
func (c *Client) handle(reply *MachineReply, report *RestoreReport) *Machine {
	m := &Machine{
		client: c, id: reply.ID, name: reply.Name, imageDigest: reply.ImageDigest, restored: report,
		state: reply.State, mounts: reply.Mounts, forward: reply.Forward,
	}
	m.observe(reply.Network, true)
	return m
}

func (c *Client) forget(m *Machine) {
	c.mu.Lock()
	delete(c.machines, m)
	c.mu.Unlock()
}

// memo keeps the first successful result of a call; a failure is not kept.
type memo[T any] struct {
	mu sync.Mutex
	v  *T
}

func (m *memo[T]) get(call func() (*T, error)) (*T, error) {
	m.mu.Lock()
	defer m.mu.Unlock()
	if m.v == nil {
		v, err := call()
		if err != nil {
			return nil, err
		}
		m.v = v
	}
	return m.v, nil
}

// flight shares one run of a call among concurrent callers; a later call runs again.
type flight struct {
	mu   sync.Mutex
	call *flightCall
}

type flightCall struct {
	done chan struct{}
	err  error
}

func (f *flight) do(run func() error) error {
	f.mu.Lock()
	if c := f.call; c != nil {
		f.mu.Unlock()
		<-c.done
		return c.err
	}
	c := &flightCall{done: make(chan struct{})}
	f.call = c
	f.mu.Unlock()
	c.err = run()
	f.mu.Lock()
	f.call = nil
	f.mu.Unlock()
	close(c.done)
	return c.err
}
