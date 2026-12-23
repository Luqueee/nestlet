package nestlet

import (
	"context"
	"errors"
	"os"
	"path/filepath"
	"sync"
)

// A local session is shared within one application, but not between applications.
var local = struct {
	sync.Mutex
	session *localSession
	pending chan struct{}
	failure error
}{}

type localSession struct {
	client *Client
	active int
	owned  int
}

func localBegin(ctx context.Context) (*localSession, error) {
	for {
		local.Lock()
		if local.failure != nil {
			err := local.failure
			local.Unlock()
			return nil, err
		}
		if local.session != nil {
			session := local.session
			session.active++
			local.Unlock()
			return session, nil
		}
		if pending := local.pending; pending != nil {
			local.Unlock()
			select {
			case <-pending:
			case <-ctx.Done():
				return nil, ctx.Err()
			}
			continue
		}
		pending := make(chan struct{})
		local.pending = pending
		local.Unlock()
		client, err := localConnect(ctx)
		local.Lock()
		var session *localSession
		if err == nil {
			session = &localSession{client: client, active: 1}
			local.session = session
		}
		local.pending = nil
		close(pending)
		local.Unlock()
		return session, err
	}
}

// localConnect opens the runtime of this application, in NESTLET_DATA_DIR when it is set.
func localConnect(ctx context.Context) (*Client, error) {
	dir, set := os.LookupEnv("NESTLET_DATA_DIR")
	if !set {
		return Connect(ctx)
	}
	if !filepath.IsAbs(dir) {
		return nil, &ConfigError{Field: "NESTLET_DATA_DIR", Problem: "must be the absolute path of a directory"}
	}
	return Connect(ctx, DataDir(dir))
}

func (s *localSession) retain() {
	local.Lock()
	s.owned++
	local.Unlock()
}

func (s *localSession) begin() {
	local.Lock()
	s.active++
	local.Unlock()
}

// finish serializes shutdown with the next startup; it never signals a recorded PID.
func (s *localSession) finish(release bool) error {
	local.Lock()
	if release {
		s.owned--
	} else {
		s.active--
	}
	if s.active != 0 || s.owned != 0 || local.session != s {
		local.Unlock()
		return nil
	}
	local.session = nil
	pending := make(chan struct{})
	local.pending = pending
	local.Unlock()
	err := s.client.Close()
	local.Lock()
	local.failure = err
	local.pending = nil
	close(pending)
	local.Unlock()
	return err
}

type localClientAPI = Client

// LocalClient provides the full client API on the automatically managed host.
// Keep it open while using machines started through its builder.
type LocalClient struct {
	*localClientAPI
	session *localSession
	once    sync.Once
	err     error
}

// OpenLocal opens the application's managed host without requiring a socket.
func OpenLocal(ctx context.Context) (*LocalClient, error) {
	session, err := localBegin(ctx)
	if err != nil {
		return nil, err
	}
	session.retain()
	_ = session.finish(false)
	return &LocalClient{localClientAPI: session.client, session: session}, nil
}

// Close releases this client; other local clients, machines and snapshots keep the host alive.
func (c *LocalClient) Close() error {
	c.once.Do(func() { c.err = c.session.finish(true) })
	return c.err
}

type localMachineAPI = Machine

// LocalMachine owns a machine on an automatically started per-application host.
type LocalMachine struct {
	*localMachineAPI
	session *localSession
	once    sync.Once
	err     error
}

func localMachine(s *localSession, machine *Machine) *LocalMachine {
	s.retain()
	return &LocalMachine{localMachineAPI: machine, session: s}
}

// Start boots an image from the local catalog without requiring a socket or client.
// configure can use the existing machine builder to select resources or networking.
func Start(ctx context.Context, image string, configure ...func(*MachineBuilder)) (*LocalMachine, error) {
	return start(ctx, func(builder *MachineBuilder) { builder.Image(ImageName(image)) }, configure)
}

// StartSystem boots a sealed system disk from the local store.
func StartSystem(ctx context.Context, disk string, configure ...func(*MachineBuilder)) (*LocalMachine, error) {
	return start(ctx, func(builder *MachineBuilder) { builder.System(DiskID(disk)) }, configure)
}

// StartSnapshot boots a new machine from a disk snapshot, which this or another program took.
func StartSnapshot(ctx context.Context, snapshot string, configure ...func(*MachineBuilder)) (*LocalMachine, error) {
	return start(ctx, func(builder *MachineBuilder) { builder.Snapshot(SnapshotName(snapshot)) }, configure)
}

func start(ctx context.Context, source func(*MachineBuilder), configure []func(*MachineBuilder)) (result *LocalMachine, err error) {
	session, err := localBegin(ctx)
	if err != nil {
		return nil, err
	}
	defer func() { err = errors.Join(err, session.finish(false)) }()
	builder := session.client.Builder("")
	source(builder)
	for _, apply := range configure {
		apply(builder)
	}
	machine, err := builder.Start(ctx)
	if err == nil {
		result = localMachine(session, machine)
	}
	return result, err
}

// Destroy releases the machine and stops the local host after its last owned resource.
func (m *LocalMachine) Destroy(ctx context.Context) error {
	m.session.begin()
	err := m.localMachineAPI.Destroy(ctx)
	if err != nil {
		return errors.Join(err, m.session.finish(false))
	}
	m.once.Do(func() { m.err = m.session.finish(true) })
	return errors.Join(m.err, m.session.finish(false))
}

// Abandon releases ownership and leaves reclaim to the host.
func (m *LocalMachine) Abandon() error {
	m.localMachineAPI.Abandon()
	m.once.Do(func() { m.err = m.session.finish(true) })
	return m.err
}

// Fork keeps the new machine on the same host as its source.
func (m *LocalMachine) Fork(ctx context.Context, options *ForkOptions) (*LocalMachine, error) {
	m.session.begin()
	machine, err := m.localMachineAPI.Fork(ctx, options)
	var result *LocalMachine
	if err == nil {
		result = localMachine(m.session, machine)
	}
	return result, errors.Join(err, m.session.finish(false))
}

type localSnapshotAPI = Snapshot

// LocalSnapshot with memory keeps the host alive until the snapshot is removed. A disk snapshot
// stays in the data directory and needs no host.
type LocalSnapshot struct {
	*localSnapshotAPI
	session *localSession
	once    sync.Once
	err     error
}

// Snapshot keeps the saved state in the application's managed host.
func (m *LocalMachine) Snapshot(ctx context.Context, name string, options *SnapshotOptions) (*LocalSnapshot, error) {
	m.session.begin()
	snapshot, err := m.localMachineAPI.Snapshot(ctx, name, options)
	var result *LocalSnapshot
	if err == nil {
		if snapshot.ContainsMemory {
			m.session.retain()
		}
		result = &LocalSnapshot{localSnapshotAPI: snapshot, session: m.session}
	}
	return result, errors.Join(err, m.session.finish(false))
}

// use begins an operation on the session that holds the snapshot: its own, or any for one that stays.
func (s *LocalSnapshot) use(ctx context.Context) (*localSession, error) {
	if !s.ContainsMemory {
		return localBegin(ctx)
	}
	s.session.begin()
	return s.session, nil
}

// Restore starts another machine from this snapshot, which was taken with memory.
func (s *LocalSnapshot) Restore(ctx context.Context, options *RestoreOptions) (*LocalMachine, error) {
	session, err := s.use(ctx)
	if err != nil {
		return nil, err
	}
	machine, err := session.client.Restore(ctx, s.localSnapshotAPI, options)
	var result *LocalMachine
	if err == nil {
		result = localMachine(session, machine)
	}
	return result, errors.Join(err, session.finish(false))
}

// Remove deletes the snapshot and releases its host ownership.
func (s *LocalSnapshot) Remove(ctx context.Context) error {
	session, err := s.use(ctx)
	if err != nil {
		return err
	}
	_, err = session.client.RemoveSnapshot(ctx, s.localSnapshotAPI)
	if err != nil || !s.ContainsMemory {
		return errors.Join(err, session.finish(false))
	}
	s.once.Do(func() { s.err = session.finish(true) })
	return errors.Join(s.err, session.finish(false))
}
