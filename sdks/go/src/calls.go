package nestlet

import (
	"context"
	"time"

	"github.com/Luqueee/nestlet/sdks/go/wire"
)

// ExecOptions are the optional arguments of an operation; the zero value of a member
// selects its default.
type ExecOptions struct {
	TimeoutMs      uint32
	MaxOutputBytes uint32
}

// RestartOptions are the optional arguments of an operation; the zero value of a member
// selects its default.
type RestartOptions struct {
	StartTimeoutMs uint32
}

// Returns a machine as the host last observed it.
func (m *Machine) Refresh(ctx context.Context) error {
	c := m.client
	req := &wire.GetMachineRequest{
		MachineId: m.id,
	}
	callCtx, cancel := context.WithTimeout(ctx, 5000*time.Millisecond)
	defer cancel()
	reply, err := c.wire.GetMachine(callCtx, req)
	if err := failure(ctx, "inspect", err); err != nil {
		return err
	}
	state, err := machineReplyFromWire(reply, m.id)
	if err != nil {
		return err
	}
	m.take(state)
	return nil
}

// Runs one command as guest root and returns when it ends or a bound is hit.
func (m *Machine) Exec(ctx context.Context, command Command, options *ExecOptions) (*ExecResult, error) {
	c := m.client
	commandArgv, commandShell, err := command.parts("command")
	if err != nil {
		return nil, err
	}
	if options == nil {
		options = &ExecOptions{}
	}
	req := &wire.ExecMachineCommandRequest{
		MachineId:      m.id,
		Argv:           commandArgv,
		Shell:          commandShell,
		TimeoutMs:      options.TimeoutMs,
		MaxOutputBytes: options.MaxOutputBytes,
	}
	callCtx, cancel := context.WithTimeout(ctx, deadlineOf(600000, req.GetTimeoutMs(), 30000, true))
	defer cancel()
	reply, err := c.wire.ExecMachineCommand(callCtx, req)
	if err := failure(ctx, "exec", err); err != nil {
		return nil, err
	}
	return execResultFromWire(reply)
}

// Powers the guest off gracefully and keeps the machine's disk under the host.
func (m *Machine) Stop(ctx context.Context) error {
	c := m.client
	req := &wire.StopMachineRequest{
		MachineId: m.id,
	}
	callCtx, cancel := context.WithTimeout(ctx, 60000*time.Millisecond)
	defer cancel()
	reply, err := c.wire.StopMachine(callCtx, req)
	if err := failure(ctx, "stop", err); err != nil {
		return err
	}
	state, err := machineReplyFromWire(reply, m.id)
	if err != nil {
		return err
	}
	m.take(state)
	return nil
}

// Gracefully shuts down and publishes the machine's overlay as a new generation.
func (m *Machine) Seal(ctx context.Context, diskID string) (*SystemDisk, error) {
	c := m.client
	if err := checkText("diskId", diskID, "", ""); err != nil {
		return nil, err
	}
	req := &wire.SealMachineRequest{
		MachineId: m.id,
		DiskId:    diskID,
		RequestId: newRequestID(),
	}
	callCtx, cancel := context.WithTimeout(ctx, 300000*time.Millisecond)
	defer cancel()
	reply, err := c.wire.SealMachine(callCtx, req)
	if err := failure(ctx, "seal", err); err != nil {
		return nil, err
	}
	result, err := systemDiskFromWire(reply)
	if err != nil {
		return nil, err
	}
	// The result exists already; a failed read must not hide it.
	againCtx, againCancel := context.WithTimeout(ctx, 5000*time.Millisecond)
	defer againCancel()
	if again, err := c.wire.GetMachine(againCtx, &wire.GetMachineRequest{MachineId: m.id}); err == nil {
		if state, err := machineReplyFromWire(again, m.id); err == nil {
			m.take(state)
		}
	}
	return result, nil
}

// Stops the machine if needed and discards everything it owns. Idempotent.
func (m *Machine) Destroy(ctx context.Context) error {
	if m.destroyed() {
		return nil
	}
	return m.destroyFlight.do(func() error {
		ctx := context.WithoutCancel(ctx)
		c := m.client
		req := &wire.DeleteMachineRequest{
			MachineId: m.id,
		}
		callCtx, cancel := context.WithTimeout(ctx, 60000*time.Millisecond)
		defer cancel()
		reply, err := c.wire.DeleteMachine(callCtx, req)
		if err := failure(ctx, "destroy", err); err != nil {
			return err
		}
		state, err := machineReplyFromWire(reply, m.id)
		if err != nil {
			return err
		}
		m.take(state)
		return nil
	})
}

// Boot a STOPPED machine again from the disks it kept: a cold boot, so memory and processes
// are gone and the disk is as the guest left it. The machine keeps its id and name. Only a
// machine that never had a volume can restart (FAILED_PRECONDITION otherwise).
// A failed boot leaves the machine STOPPED with its disks, ready for another try.
func (m *Machine) Restart(ctx context.Context, options *RestartOptions) error {
	c := m.client
	if options == nil {
		options = &RestartOptions{}
	}
	req := &wire.RestartMachineRequest{
		MachineId:      m.id,
		StartTimeoutMs: options.StartTimeoutMs,
		RequestId:      newRequestID(),
	}
	callCtx, cancel := context.WithTimeout(ctx, deadlineOf(180000, req.GetStartTimeoutMs(), 30000, false))
	defer cancel()
	reply, err := c.wire.RestartMachine(callCtx, req)
	if err := failure(ctx, "restart", err); err != nil {
		return err
	}
	state, err := machineReplyFromWire(reply, m.id)
	if err != nil {
		return err
	}
	m.take(state)
	return nil
}
