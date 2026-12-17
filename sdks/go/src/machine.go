package nestlet

import (
	"context"
	"sync"
	"time"

	"github.com/Luqueee/nestlet/sdks/go/wire"
)

// Machine is a running or stopped machine of a host. Its methods (Exec, Stop, Restart, Seal,
// Destroy, Refresh, Fork, Snapshot, Commit, Files) are generated. State and Mounts are what the
// host last said, from a call on this machine or its owner stream; Refresh asks again.
type Machine struct {
	client      *Client
	id          string
	name        string
	imageDigest string
	restored    *RestoreReport

	destroyFlight flight
	stopOwner     context.CancelFunc

	mu      sync.Mutex
	state   MachineState
	mounts  []MachineMount
	network *MachineNetwork
	forward *MachineForward
}

// ID is the identity the host gave the machine.
func (m *Machine) ID() string { return m.id }

// Name is the name given at start, or "".
func (m *Machine) Name() string { return m.name }

// ImageDigest is the digest of the image the machine booted, or "" for a system disk.
func (m *Machine) ImageDigest() string { return m.imageDigest }

// Restored is what restoring a snapshot reports; nil for a machine that was not restored.
func (m *Machine) Restored() *RestoreReport { return m.restored }

// State is the last state the host reported.
func (m *Machine) State() MachineState {
	m.mu.Lock()
	defer m.mu.Unlock()
	return m.state
}

// Mounts are the effective mounts of a running machine; none once it has stopped.
func (m *Machine) Mounts() []MachineMount {
	m.mu.Lock()
	defer m.mu.Unlock()
	return m.mounts
}

// Network is the latest guest observation of the machine's network, nil without one.
func (m *Machine) Network() *MachineNetwork {
	m.mu.Lock()
	defer m.mu.Unlock()
	return m.network
}

// Forward is where the host published the forward requested with Forward on the builder: a
// loopback endpoint, nil without a forward and once the machine is not running. It is what the
// host last said, not a probe: it never means the service in the guest is ready.
func (m *Machine) Forward() *MachineForward {
	m.mu.Lock()
	defer m.mu.Unlock()
	if m.state != MachineStateRunning {
		return nil
	}
	return m.forward
}

// IP is the confirmed IPv4 address of the guest, or "".
func (m *Machine) IP() string {
	if n := m.Network(); n != nil {
		return n.Address
	}
	return ""
}

func (m *Machine) machineTarget() string { return m.id }

func (m *Machine) destroyed() bool { return m.State() == MachineStateDestroyed }

// take adopts the answer to a request about this machine.
func (m *Machine) take(reply *MachineReply) {
	m.mu.Lock()
	m.state, m.mounts, m.forward = reply.State, reply.Mounts, reply.Forward
	m.observeLocked(reply.Network, true)
	gone := m.state == MachineStateDestroyed
	m.mu.Unlock()
	if gone {
		m.release()
	}
}

// seen adopts a message of the owner stream, which carries the observation only.
func (m *Machine) seen(reply *MachineReply) {
	if reply.State == MachineStateDestroyed {
		m.take(reply)
		return
	}
	m.observe(reply.Network, false)
}

func (m *Machine) observe(incoming *MachineNetwork, direct bool) {
	m.mu.Lock()
	defer m.mu.Unlock()
	m.observeLocked(incoming, direct)
}

// observeLocked keeps what the handle knows about the network. A reply that omits the network
// leaves it alone unless it answers a direct request about this machine; an older observation
// never replaces a newer one, and a status without an observation (zero time: no guest to ask
// now) replaces any; a machine that is not running has no guest to ask.
func (m *Machine) observeLocked(incoming *MachineNetwork, direct bool) {
	switch {
	case incoming != nil:
		if m.network == nil || incoming.ObservedAt.IsZero() || !incoming.ObservedAt.Before(m.network.ObservedAt) {
			m.network = incoming
		}
	case direct:
		m.network = nil
	}
	if m.state != MachineStateRunning && m.network != nil && m.network.State == NetworkStateConfigured {
		lost := *m.network
		lost.State, lost.Address, lost.Prefix, lost.Gateway, lost.DNS = NetworkStateUnknown, "", 0, "", nil
		m.network = &lost
	}
}

// Abandon stops keeping the machine alive without destroying it: it ends the owner stream and
// removes the machine from what Close destroys, leaving it to the host's reclaim. Calls on the
// handle keep working until the host has reclaimed the machine; a caller that wants it gone now
// calls Destroy.
func (m *Machine) Abandon() { m.release() }

// release ends what keeps the machine alive: its owner stream and its place in the client.
func (m *Machine) release() {
	if m.stopOwner != nil {
		m.stopOwner()
	}
	m.client.forget(m)
}

// keepAlive holds the owner stream, `MachinesService.OwnMachine`: the host keeps the machine alive while the
// stream is open and reclaims it after it ends, so no timer is needed. A stream that ends on its
// own (the host replaced this owner or the connection dropped) leaves the host to say what
// became of the machine: Refresh asks it.
func (m *Machine) keepAlive(parent context.Context) {
	ctx, cancel := context.WithCancel(parent)
	m.stopOwner = cancel
	go func() {
		// No deadline: the stream lives as long as its owner.
		stream, err := m.client.wire.OwnMachine(ctx, &wire.OwnMachineRequest{MachineId: m.id})
		for err == nil {
			var reply *wire.Machine
			if reply, err = stream.Recv(); err != nil {
				break
			}
			if state, convErr := machineReplyFromWire(reply, m.id); convErr == nil {
				m.seen(state)
			}
		}
		if ctx.Err() == nil {
			ask, done := context.WithTimeout(ctx, 5*time.Second)
			defer done()
			_ = m.Refresh(ask)
		}
	}()
}
