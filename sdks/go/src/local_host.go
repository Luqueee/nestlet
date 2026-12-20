package nestlet

import (
	"bufio"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"time"
)

// startLocal starts one managed host. Closing lifetime, not a saved PID, ends it.
func startLocal(ctx context.Context) (*Client, error) {
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	// A system install is never shadowed by the engine.
	args := []string{"--managed"}
	program, err := exec.LookPath("nestlet-host")
	if err != nil {
		engine, engineErr := ensureEngine(ctx)
		if engineErr != nil {
			return nil, fmt.Errorf("%w (engine: %v)", exec.ErrNotFound, engineErr)
		}
		program, args = filepath.Join(engine, "bin", "nestlet-host"), []string{"--engine", engine, "--managed"}
	}
	dir, err := os.MkdirTemp("", "nestlet-")
	if err != nil {
		return nil, err
	}
	lifetimeRead, lifetimeWrite, err := os.Pipe()
	if err != nil {
		_ = os.RemoveAll(dir)
		return nil, err
	}
	readyRead, readyWrite, err := os.Pipe()
	if err != nil {
		_ = lifetimeRead.Close()
		_ = lifetimeWrite.Close()
		_ = os.RemoveAll(dir)
		return nil, err
	}
	socket := filepath.Join(dir, "host.sock")
	cmd := exec.Command(program, append(args, "--socket", socket)...)
	cmd.ExtraFiles = []*os.File{lifetimeRead, readyWrite}
	err = cmd.Start()
	_ = lifetimeRead.Close()
	_ = readyWrite.Close()
	if err != nil {
		_ = lifetimeWrite.Close()
		_ = readyRead.Close()
		_ = os.RemoveAll(dir)
		return nil, err
	}
	exited := make(chan struct{})
	var processError error
	go func() {
		processError = cmd.Wait()
		close(exited)
	}()
	stop := func(startupClean bool) error {
		_ = lifetimeWrite.Close()
		select {
		case <-exited:
			var exit *exec.ExitError
			if processError != nil && (!startupClean || (errors.As(processError, &exit) && exit.ExitCode() == 70)) {
				return fmt.Errorf("nestlet: host shutdown unconfirmed; retained directory %s: %w", dir, processError)
			}
			return os.RemoveAll(dir)
		case <-time.After(20 * time.Second):
			return fmt.Errorf("nestlet: host shutdown unconfirmed; retained directory %s", dir)
		}
	}
	type readyResult struct {
		Status  string `json:"status"`
		Code    string `json:"code"`
		Message string `json:"message"`
		Cleanup string `json:"cleanup"`
	}
	type readiness struct {
		err   error
		clean bool
	}
	result := make(chan readiness, 1)
	go func() {
		defer readyRead.Close()
		line, err := bufio.NewReader(io.LimitReader(readyRead, 4097)).ReadBytes('\n')
		if err != nil || len(line) > 4096 {
			result <- readiness{err: errors.New("nestlet: invalid or incomplete host readiness")}
			return
		}
		var reply readyResult
		if json.Unmarshal(line, &reply) != nil {
			result <- readiness{err: errors.New("nestlet: invalid host readiness")}
			return
		}
		switch {
		case reply.Status == "ready":
			result <- readiness{}
		case reply.Status == "error" && reply.Code != "" && reply.Message != "":
			result <- readiness{err: fmt.Errorf("nestlet: host startup failed (%s): %s", reply.Code, reply.Message), clean: reply.Cleanup == "none" || reply.Cleanup == "confirmed"}
		default:
			result <- readiness{err: errors.New("nestlet: invalid host readiness")}
		}
	}()
	deadline := time.NewTimer(socketWait)
	defer deadline.Stop()
	startupClean := false
	select {
	case reply := <-result:
		err, startupClean = reply.err, reply.clean
	case <-ctx.Done():
		err = ctx.Err()
	case <-deadline.C:
		err = errors.New("nestlet: host startup timed out")
	}
	if err != nil {
		_ = readyRead.Close()
		return nil, errors.Join(err, stop(startupClean))
	}
	client, err := connect("unix:"+socket, func() error { return stop(false) })
	if err != nil {
		return nil, errors.Join(err, stop(false))
	}
	return client, nil
}
