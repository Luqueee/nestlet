package nestlet

import (
	"context"
	"errors"
	"io"
	"net"
	"path/filepath"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"google.golang.org/genproto/googleapis/rpc/errdetails"
	"google.golang.org/grpc"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/status"

	"github.com/Luqueee/nestlet/sdks/go/wire"
)

type runStream = grpc.BidiStreamingServer[wire.RunMachineProcessRequest, wire.RunMachineProcessResponse]

// processHost serves the machine of forwardHost and runs each process stream with `run`.
type processHost struct {
	*forwardHost
	run     func(runStream) error
	streams atomic.Int32
}

func (h *processHost) RunMachineProcess(s runStream) error {
	h.streams.Add(1)
	return h.run(s)
}

func serveProcess(t *testing.T, offered bool, run func(runStream) error) (*Machine, *processHost) {
	t.Helper()
	h := &processHost{forwardHost: offering(false), run: run}
	h.caps.MachineProcess = offered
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
	m, err := c.Builder("").System(DiskID("base")).Start(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	return m, h
}

func started() *wire.RunMachineProcessResponse {
	return &wire.RunMachineProcessResponse{Message: &wire.RunMachineProcessResponse_Started{Started: true}}
}

func output(stdout bool, data string) *wire.RunMachineProcessResponse {
	if stdout {
		return &wire.RunMachineProcessResponse{Message: &wire.RunMachineProcessResponse_Stdout{Stdout: []byte(data)}}
	}
	return &wire.RunMachineProcessResponse{Message: &wire.RunMachineProcessResponse_Stderr{Stderr: []byte(data)}}
}

func exited(outcome *wire.ProcessExit) *wire.RunMachineProcessResponse {
	return &wire.RunMachineProcessResponse{Message: &wire.RunMachineProcessResponse_Exit{Exit: outcome}}
}

func exitCode(code int32) *wire.RunMachineProcessResponse {
	return exited(&wire.ProcessExit{Outcome: &wire.ProcessExit_Code{Code: code}})
}

func TestSpawnRelaysInputAndOutputAndEndsWithTheExit(t *testing.T) {
	received := make(chan *wire.RunMachineProcessRequest, 16)
	m, _ := serveProcess(t, true, func(s runStream) error {
		for {
			r, err := s.Recv()
			if err != nil {
				return nil
			}
			received <- r
			switch r.GetMessage().(type) {
			case *wire.RunMachineProcessRequest_Start:
				_ = s.Send(started())
				_ = s.Send(output(true, "he"))
				_ = s.Send(output(true, "llo"))
				_ = s.Send(output(false, "oops"))
			case *wire.RunMachineProcessRequest_Eof:
				return s.Send(exitCode(7))
			}
		}
	})
	p, err := m.Spawn(context.Background(), []string{"/bin/cat", "x"}, &ProcessOptions{
		Env: map[string]string{"A": "b"}, Cwd: "/tmp", User: "app:web", Stdin: true,
	})
	if err != nil {
		t.Fatal(err)
	}
	start := (<-received).GetStart()
	if start.GetMachineId() != "m1" || len(start.GetArgv()) != 2 || start.GetCwd() != "/tmp" || start.GetUser() != "app:web" ||
		!start.GetStdin() || len(start.GetEnv()) != 1 || start.GetEnv()[0].GetKey() != "A" || start.GetEnv()[0].GetValue() != "b" {
		t.Fatalf("start: %v", start)
	}
	stdout, stderr := make(chan string, 1), make(chan string, 1)
	go func() { b, _ := io.ReadAll(p.Stdout()); stdout <- string(b) }()
	go func() { b, _ := io.ReadAll(p.Stderr()); stderr <- string(b) }()
	// A message over the host's limit is split.
	big := make([]byte, maxProcessInput+5)
	if n, err := p.Stdin().Write(big); err != nil || n != len(big) {
		t.Fatalf("write: %d %v", n, err)
	}
	if got := len((<-received).GetStdin()); got != maxProcessInput {
		t.Fatalf("first chunk: %d", got)
	}
	if got := len((<-received).GetStdin()); got != 5 {
		t.Fatalf("second chunk: %d", got)
	}
	if err := p.Stdin().Close(); err != nil {
		t.Fatal(err)
	}
	exit, err := p.Wait()
	if err != nil || exit.Code == nil || *exit.Code != 7 || exit.Signal != nil {
		t.Fatalf("exit %+v %v", exit, err)
	}
	if got := <-stdout; got != "hello" {
		t.Fatalf("stdout %q", got)
	}
	if got := <-stderr; got != "oops" {
		t.Fatalf("stderr %q", got)
	}
	// Once it has ended nothing more can be sent.
	if _, err := p.Stdin().Write([]byte("late")); !errors.Is(err, io.ErrClosedPipe) {
		t.Fatalf("late write: %v", err)
	}
	if err := p.Close(); err != nil {
		t.Fatal(err)
	}
}

func TestATerminalProcessTakesResizesAndHasNoStderr(t *testing.T) {
	received := make(chan *wire.RunMachineProcessRequest, 4)
	m, _ := serveProcess(t, true, func(s runStream) error {
		for {
			r, err := s.Recv()
			if err != nil {
				return nil
			}
			received <- r
			if r.GetStart() != nil {
				_ = s.Send(started())
			}
			if r.GetResize() != nil {
				return s.Send(exited(&wire.ProcessExit{Outcome: &wire.ProcessExit_Signal{Signal: 9}}))
			}
		}
	})
	p, err := m.Spawn(context.Background(), []string{"sh"}, &ProcessOptions{Terminal: &TerminalSize{Rows: 24, Cols: 80}})
	if err != nil {
		t.Fatal(err)
	}
	if p.Stderr() != nil || p.Stdin() != nil {
		t.Fatal("a terminal process without stdin has neither stderr nor stdin")
	}
	if start := (<-received).GetStart(); start.GetTerminal().GetRows() != 24 || start.GetTerminal().GetCols() != 80 {
		t.Fatalf("start: %v", start)
	}
	configProblem(t, p.Resize(0, 1), "terminal")
	if err := p.Resize(30, 100); err != nil {
		t.Fatal(err)
	}
	if r := (<-received).GetResize(); r.GetRows() != 30 || r.GetCols() != 100 {
		t.Fatalf("resize: %v", r)
	}
	exit, err := p.Wait()
	if err != nil || exit.Signal == nil || *exit.Signal != 9 || exit.Code != nil {
		t.Fatalf("exit %+v %v", exit, err)
	}
}

func TestAProcessWithoutATerminalRefusesResizes(t *testing.T) {
	m, _ := serveProcess(t, true, func(s runStream) error {
		_, _ = s.Recv()
		_ = s.Send(started())
		<-s.Context().Done()
		return nil
	})
	p, err := m.Spawn(context.Background(), []string{"sh"}, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer p.Close()
	configProblem(t, p.Resize(1, 1), "terminal")
}

func TestCloseEndsTheStreamEvenWhenNobodyReadsTheOutput(t *testing.T) {
	cancelled := make(chan struct{})
	m, _ := serveProcess(t, true, func(s runStream) error {
		_, _ = s.Recv()
		_ = s.Send(started())
		for i := 0; ; i++ {
			if err := s.Send(output(true, "x")); err != nil {
				close(cancelled)
				return nil
			}
		}
	})
	p, err := m.Spawn(context.Background(), []string{"yes"}, nil)
	if err != nil {
		t.Fatal(err)
	}
	time.Sleep(50 * time.Millisecond)
	if err := p.Close(); err != nil {
		t.Fatal(err)
	}
	if err := p.Close(); err != nil {
		t.Fatal(err)
	}
	select {
	case <-cancelled:
	case <-time.After(5 * time.Second):
		t.Fatal("the host's stream was not cancelled")
	}
	if _, err := p.Wait(); err == nil {
		t.Fatal("a killed process reported success")
	}
}

func TestACancelledContextEndsTheProcess(t *testing.T) {
	m, _ := serveProcess(t, true, func(s runStream) error {
		_, _ = s.Recv()
		_ = s.Send(started())
		<-s.Context().Done()
		return nil
	})
	ctx, cancel := context.WithCancel(context.Background())
	p, err := m.Spawn(ctx, []string{"sleep", "100"}, nil)
	if err != nil {
		t.Fatal(err)
	}
	cancel()
	if _, err := p.Wait(); !errors.Is(err, context.Canceled) {
		t.Fatalf("got %v", err)
	}
}

func TestAHostFailureMidRunCarriesItsStructuredReason(t *testing.T) {
	m, _ := serveProcess(t, true, func(s runStream) error {
		_, _ = s.Recv()
		_ = s.Send(started())
		st, _ := status.New(codes.Aborted, "secret host text").WithDetails(&errdetails.ErrorInfo{Reason: "aborted"})
		return st.Err()
	})
	p, err := m.Spawn(context.Background(), []string{"a"}, nil)
	if err != nil {
		t.Fatal(err)
	}
	_, err = p.Wait()
	var failure *Error
	if !errors.As(err, &failure) || failure.Code != codes.Aborted || failure.Reason != "aborted" {
		t.Fatalf("got %v", err)
	}
	if got := err.Error(); len(got) == 0 || strings.Contains(got, "secret") {
		t.Fatalf("the host's text leaked: %q", got)
	}
	if _, err := io.ReadAll(p.Stdout()); !errors.As(err, &failure) {
		t.Fatalf("stdout does not report the failure: %v", err)
	}
}

func TestAStreamThatEndsWithoutAnExitIsALostProcess(t *testing.T) {
	m, _ := serveProcess(t, true, func(s runStream) error {
		_, _ = s.Recv()
		return s.Send(started())
	})
	p, err := m.Spawn(context.Background(), []string{"a"}, nil)
	if err != nil {
		t.Fatal(err)
	}
	_, err = p.Wait()
	var failure *Error
	if !errors.As(err, &failure) || failure.Kind != KindUnavailable {
		t.Fatalf("got %v", err)
	}
}

func TestARefusedStartFailsSpawnWithTheHostReason(t *testing.T) {
	m, _ := serveProcess(t, true, func(s runStream) error {
		_, _ = s.Recv()
		st, _ := status.New(codes.InvalidArgument, "secret").WithDetails(&errdetails.ErrorInfo{Reason: "invalid_argument"})
		return st.Err()
	})
	_, err := m.Spawn(context.Background(), []string{"a"}, &ProcessOptions{User: "nobody"})
	var failure *Error
	if !errors.As(err, &failure) || failure.Kind != KindInvalidArgument {
		t.Fatalf("got %v", err)
	}
}

func TestAHostWithoutTheCapabilityRefusesBeforeOpeningAStream(t *testing.T) {
	m, h := serveProcess(t, false, func(runStream) error { return nil })
	_, err := m.Spawn(context.Background(), []string{"a"}, nil)
	var failure *Error
	if !errors.As(err, &failure) || failure.Kind != KindUnsupportedCapability || failure.Code != codes.FailedPrecondition {
		t.Fatalf("got %v", err)
	}
	if h.streams.Load() != 0 {
		t.Fatal("a stream was opened")
	}
}

func TestInvalidProcessInputNeverReachesTheHost(t *testing.T) {
	m, h := serveProcess(t, true, func(runStream) error { return nil })
	ctx := context.Background()
	cases := []struct {
		argv    []string
		options *ProcessOptions
		field   string
	}{
		{nil, nil, "argv"},
		{[]string{""}, nil, "argv"},
		{[]string{"a\x00"}, nil, "argv"},
		{[]string{"a"}, &ProcessOptions{Env: map[string]string{"A=B": "x"}}, "env"},
		{[]string{"a"}, &ProcessOptions{Env: map[string]string{"A": "x\x00"}}, "env"},
		{[]string{"a"}, &ProcessOptions{Cwd: "relative"}, "cwd"},
		{[]string{"a"}, &ProcessOptions{User: string(make([]byte, 257))}, "user"},
		{[]string{"a"}, &ProcessOptions{Terminal: &TerminalSize{Rows: 0, Cols: 1}}, "terminal"},
		{[]string{"a"}, &ProcessOptions{Terminal: &TerminalSize{Rows: 1, Cols: 65536}}, "terminal"},
	}
	for _, c := range cases {
		_, err := m.Spawn(ctx, c.argv, c.options)
		configProblem(t, err, c.field)
	}
	if h.streams.Load() != 0 {
		t.Fatal("a stream was opened")
	}
}
