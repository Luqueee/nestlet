package nestlet

import (
	"context"
	"errors"
	"io"
	"strings"
	"sync"

	"google.golang.org/grpc"
	"google.golang.org/grpc/codes"

	"github.com/Luqueee/nestlet/sdks/go/wire"
)

const (
	maxProcessArgs   = 1024
	maxProcessString = 16384
	maxProcessUser   = 256
	maxProcessSize   = 65535
	// maxProcessInput is the host's limit of one input message.
	maxProcessInput = 1 << 20
)

// TerminalSize is the size of a terminal; both values are 1 to 65535.
type TerminalSize struct{ Rows, Cols uint32 }

// ProcessOptions are the optional parts of Machine.Spawn.
type ProcessOptions struct {
	// Env is added to the machine's base environment: the image config's Env for an image machine,
	// only a default PATH for a system-disk machine. A name given here replaces the base value.
	// Nothing is inherited from the agent or from the caller.
	Env map[string]string
	// Cwd is an absolute directory in the machine's process root. Empty selects the image's working
	// directory for an image machine and "/" for a system-disk machine.
	Cwd string
	// User is "name[:group]", each a name or a number, resolved by the guest in its own
	// /etc/passwd and /etc/group; an unknown name fails the start. Empty selects the image's user
	// for an image machine and root for a system-disk machine. It selects the identity only: it is
	// not a sandbox, and root and numeric ids are valid choices.
	User string
	// Stdin makes the process take input through Process.Stdin; without it stdin is closed.
	Stdin bool
	// Terminal runs the process on a pseudo-terminal; its stderr then comes through Stdout.
	Terminal *TerminalSize
}

// ProcessExit is how a process ended: exactly one of the two is set.
type ProcessExit struct {
	// Code is the exit status, set when the process exited by itself.
	Code *int32
	// Signal is the number of the signal that ended the process.
	Signal *int32
}

// Process is one process of a running machine. Its lifetime is its stream: Close, the end of the
// context given to Spawn, and a machine that stops, restarts or is destroyed end it. Read Stdout and
// Stderr together: a stream nobody reads holds the other back.
type Process struct {
	stream grpc.BidiStreamingClient[wire.RunMachineProcessRequest, wire.RunMachineProcessResponse]
	cancel context.CancelFunc

	sendMu   sync.Mutex
	terminal bool
	stdin    *processInput
	stdout   *io.PipeReader
	stderr   *io.PipeReader

	done chan struct{}
	exit ProcessExit
	err  error
}

// Stdin is nil unless the process was started with ProcessOptions.Stdin. Its Close ends the input.
func (p *Process) Stdin() io.WriteCloser {
	if p.stdin == nil {
		return nil
	}
	return p.stdin
}

// Stdout reads what the process writes; with a terminal, also what it writes to stderr. It ends
// when the process does, with the error of the stream when that failed.
func (p *Process) Stdout() io.Reader { return p.stdout }

// Stderr is nil with a terminal.
func (p *Process) Stderr() io.Reader {
	if p.stderr == nil {
		return nil
	}
	return p.stderr
}

// Resize changes the size of the terminal. It needs a process started with a terminal.
func (p *Process) Resize(rows, cols uint32) error {
	if err := checkTerminal(&TerminalSize{rows, cols}); err != nil {
		return err
	}
	if !p.terminal {
		return &ConfigError{Field: "terminal", Problem: "the process has none"}
	}
	return p.send(&wire.RunMachineProcessRequest{Message: &wire.RunMachineProcessRequest_Resize{
		Resize: &wire.TerminalSize{Rows: rows, Cols: cols},
	}})
}

// Wait blocks until the process has ended and returns how. The error is that of the stream when
// it failed: a machine that stopped meanwhile is an *Error with code Aborted.
func (p *Process) Wait() (ProcessExit, error) {
	<-p.done
	return p.exit, p.err
}

// Close ends the process, which the guest kills when its stream goes away, and waits for the
// stream to end. It is safe to call more than once.
func (p *Process) Close() error {
	p.cancel()
	<-p.done
	return nil
}

func (p *Process) send(message *wire.RunMachineProcessRequest) error {
	p.sendMu.Lock()
	defer p.sendMu.Unlock()
	select {
	case <-p.done:
		return io.ErrClosedPipe
	default:
	}
	if err := p.stream.Send(message); err != nil {
		if errors.Is(err, io.EOF) {
			return io.ErrClosedPipe
		}
		return err
	}
	return nil
}

type processInput struct{ p *Process }

func (in *processInput) Write(data []byte) (int, error) {
	written := 0
	for len(data) > 0 {
		chunk := data[:min(len(data), maxProcessInput)]
		if err := in.p.send(&wire.RunMachineProcessRequest{Message: &wire.RunMachineProcessRequest_Stdin{Stdin: chunk}}); err != nil {
			return written, err
		}
		written += len(chunk)
		data = data[len(chunk):]
	}
	return written, nil
}

func (in *processInput) Close() error {
	return in.p.send(&wire.RunMachineProcessRequest{Message: &wire.RunMachineProcessRequest_Eof{Eof: true}})
}

func cleanText(value string, limit int) bool {
	return len(value) <= limit && !strings.ContainsRune(value, 0)
}

func checkTerminal(size *TerminalSize) error {
	if size.Rows < 1 || size.Rows > maxProcessSize || size.Cols < 1 || size.Cols > maxProcessSize {
		return &ConfigError{Field: "terminal", Problem: "rows and cols must be from 1 to 65535"}
	}
	return nil
}

func checkProcess(argv []string, o *ProcessOptions) error {
	if len(argv) == 0 || len(argv) > maxProcessArgs || argv[0] == "" {
		return &ConfigError{Field: "argv", Problem: "must be 1 to 1024 strings, the first not empty"}
	}
	for _, arg := range argv {
		if !cleanText(arg, maxProcessString) {
			return &ConfigError{Field: "argv", Problem: "must hold strings without NUL"}
		}
	}
	for key, value := range o.Env {
		if key == "" || strings.Contains(key, "=") || !cleanText(key, maxProcessString) || !cleanText(value, maxProcessString) {
			return &ConfigError{Field: "env", Problem: "needs keys without \"=\" and strings without NUL"}
		}
	}
	if !cleanText(o.Cwd, maxProcessString) || (o.Cwd != "" && o.Cwd[0] != '/') {
		return &ConfigError{Field: "cwd", Problem: "must be an absolute path"}
	}
	if !cleanText(o.User, maxProcessUser) {
		return &ConfigError{Field: "user", Problem: "must be name[:group]"}
	}
	if o.Terminal != nil {
		return checkTerminal(o.Terminal)
	}
	return nil
}

func processStart(id string, argv []string, o *ProcessOptions) *wire.RunMachineProcessRequest {
	start := &wire.ProcessStart{MachineId: id, Argv: argv, Cwd: o.Cwd, User: o.User, Stdin: o.Stdin}
	for key, value := range o.Env {
		start.Env = append(start.Env, &wire.ProcessEnv{Key: key, Value: value})
	}
	if o.Terminal != nil {
		start.Terminal = &wire.TerminalSize{Rows: o.Terminal.Rows, Cols: o.Terminal.Cols}
	}
	return &wire.RunMachineProcessRequest{Message: &wire.RunMachineProcessRequest_Start{Start: start}}
}

// Spawn starts an interactive process in the running machine and returns once the guest has started
// it. ctx governs the process: when it ends the process is killed. A host or guest that cannot run
// processes fails with kind KindUnsupportedCapability.
func (m *Machine) Spawn(ctx context.Context, argv []string, options *ProcessOptions) (*Process, error) {
	if options == nil {
		options = &ProcessOptions{}
	}
	if err := checkProcess(argv, options); err != nil {
		return nil, err
	}
	c := m.client
	if _, err := c.gate(ctx, "run", func(h *HostCapabilities) bool { return h.MachineProcess }, KindUnsupportedCapability); err != nil {
		return nil, err
	}
	callCtx, cancel := context.WithCancel(ctx)
	stream, err := c.wire.RunMachineProcess(callCtx)
	if err != nil {
		cancel()
		return nil, failure(ctx, "run", err)
	}
	if err := stream.Send(processStart(m.id, argv, options)); err != nil {
		cancel()
		return nil, failure(ctx, "run", err)
	}
	first, err := stream.Recv()
	if err == nil && !first.GetStarted() {
		err = errors.New("nestlet: the host did not confirm the process")
	}
	if err != nil {
		cancel()
		return nil, failure(ctx, "run", err)
	}
	p := &Process{stream: stream, cancel: cancel, terminal: options.Terminal != nil, done: make(chan struct{})}
	var stdoutWriter, stderrWriter *io.PipeWriter
	p.stdout, stdoutWriter = io.Pipe()
	if options.Terminal == nil {
		p.stderr, stderrWriter = io.Pipe()
	}
	if options.Stdin {
		p.stdin = &processInput{p}
	}
	go p.pump(ctx, stdoutWriter, stderrWriter)
	go p.unblock(callCtx)
	return p, nil
}

// unblock lets a pump held by a reader that went away end once the process is cancelled: the
// pipes are closed from the reading side, which fails the pump's write.
func (p *Process) unblock(ctx context.Context) {
	select {
	case <-ctx.Done():
		p.stdout.CloseWithError(ctx.Err())
		if p.stderr != nil {
			p.stderr.CloseWithError(ctx.Err())
		}
	case <-p.done:
	}
}

// pump relays the replies until the stream ends; a reader that is slow holds the stream back.
func (p *Process) pump(ctx context.Context, stdout, stderr *io.PipeWriter) {
	err := p.relay(stdout, stderr)
	err = failure(ctx, "run", err)
	if err == nil {
		err = p.exitError()
	}
	p.err = err
	stdout.CloseWithError(err)
	if stderr != nil {
		stderr.CloseWithError(err)
	}
	close(p.done)
	p.cancel()
}

func (p *Process) exitError() error {
	if p.exit.Code == nil && p.exit.Signal == nil {
		return &Error{Operation: "run", Code: codes.Unavailable, Kind: KindUnavailable}
	}
	return nil
}

func (p *Process) relay(stdout, stderr *io.PipeWriter) error {
	for {
		reply, err := p.stream.Recv()
		if err != nil {
			if errors.Is(err, io.EOF) {
				return nil
			}
			return err
		}
		switch message := reply.GetMessage().(type) {
		case *wire.RunMachineProcessResponse_Stdout:
			if _, err := stdout.Write(message.Stdout); err != nil {
				return err
			}
		case *wire.RunMachineProcessResponse_Stderr:
			if stderr == nil {
				return invalidReply("process output")
			}
			if _, err := stderr.Write(message.Stderr); err != nil {
				return err
			}
		case *wire.RunMachineProcessResponse_Exit:
			switch outcome := message.Exit.GetOutcome().(type) {
			case *wire.ProcessExit_Code:
				code := outcome.Code
				p.exit.Code = &code
			case *wire.ProcessExit_Signal:
				signal := outcome.Signal
				p.exit.Signal = &signal
			}
			return nil
		default:
			return invalidReply("process reply")
		}
	}
}
