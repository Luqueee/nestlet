package main

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"net"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"syscall"
	"time"

	nestlet "github.com/Luqueee/nestlet/sdks/go/src"
)

const mib = 1024 * 1024

// runningHost is a real nestlet-host over a placeholder install directory, with a stand-in for QEMU that exits at
// once: nothing boots, so only what the host decides on its own (catalog, volumes, refusals) is
// served. It approves the bridge `br0`, sets no default bridge and allows 64 MiB volumes.
type runningHost struct {
	client *nestlet.Client
	// socket is the host's Unix socket: a second client of the scenario dials it.
	socket string
	// terminate ends the host this runner started and removes its directory.
	terminate func()
	dir       string
	// fixtures are the values the host provides to `$fixture` (none on a fake host).
	fixtures map[string]string
}

func (h *runningHost) stop() {
	_ = h.client.Close()
	h.terminate()
	if h.dir != "" {
		_ = os.RemoveAll(h.dir)
	}
}

func startFake(ctx context.Context, bin string, limits map[string]any) (*runningHost, error) {
	dir, err := os.MkdirTemp("", "nh-")
	if err != nil {
		return nil, err
	}
	fail := func(err error) (*runningHost, error) {
		_ = os.RemoveAll(dir)
		return nil, err
	}
	version, err := hostVersion(bin)
	if err != nil {
		return fail(err)
	}
	// An install-shaped data directory of placeholder guest files.
	guest := filepath.Join(dir, "data/nestlet/guest", version)
	if err := os.MkdirAll(guest, 0o755); err != nil {
		return fail(err)
	}
	for _, name := range []string{"kernel", "initramfs.cpio.gz", "boot.qcow2", "blank.qcow2"} {
		if err := os.WriteFile(filepath.Join(guest, name), []byte("x"), 0o644); err != nil {
			return fail(err)
		}
	}
	for _, name := range []string{"ovmf-code", "ovmf-vars"} {
		if err := os.WriteFile(filepath.Join(dir, name), []byte("x"), 0o644); err != nil {
			return fail(err)
		}
	}
	if err := os.Mkdir(filepath.Join(dir, "cache"), 0o755); err != nil {
		return fail(err)
	}
	tool := filepath.Join(dir, "tool")
	if err := os.WriteFile(tool, []byte("#!/bin/sh\nexit 1\n"), 0o755); err != nil {
		return fail(err)
	}
	config := map[string]any{
		"backend":          map[string]string{"kind": "qemu", "qemu": tool, "qemu_img": tool},
		"cache_dir":        filepath.Join(dir, "cache"),
		"store":            filepath.Join(dir, "system-disks"),
		"firmware":         map[string]string{"code": filepath.Join(dir, "ovmf-code"), "vars_template": filepath.Join(dir, "ovmf-vars")},
		"bridges":          []string{"br0"},
		"nat":              true,
		"max_volume_bytes": 64 * mib,
		"lease_ms":         1000,
	}
	for key, value := range limits {
		config[key] = setting(value)
	}
	client, socket, terminate, err := launchHost(ctx, hostSpec{executable: bin, config: config, dataHome: filepath.Join(dir, "data")})
	if err != nil {
		return fail(fmt.Errorf("starting nestlet-host: %w", err))
	}
	return &runningHost{client: client, socket: socket, terminate: terminate, dir: dir, fixtures: map[string]string{}}, nil
}

// hostVersion asks a host binary for its version, which names its guest/<version> directory.
func hostVersion(bin string) (string, error) {
	out, err := exec.Command(bin, "--version").Output()
	if err != nil {
		return "", fmt.Errorf("%s --version: %w", bin, err)
	}
	fields := strings.Fields(string(out))
	if len(fields) != 2 {
		return "", fmt.Errorf("unexpected version output %q", out)
	}
	return fields[1], nil
}

// setting is a `setup.system` value as the host's configuration has it: a limit is an unsigned
// integer, a flag (`nat`) stays a boolean.
func setting(value any) any {
	if n, ok := value.(float64); ok {
		return uint64(n)
	}
	return value
}

// hostSpec is one host of a scenario: the `host.json` fields (the socket is added) and the
// install-shaped directory its guest assets come from.
type hostSpec struct {
	executable string
	config     map[string]any
	dataHome   string
}

// launchHost starts a nestlet-host with a per-scenario host.json and keeps the socket and the host
// apart from the client: a scenario with two clients closes one and dials the other while the host
// stays. The SDK's private host has no such seam, and it may not grow a public API for tests.
func launchHost(ctx context.Context, spec hostSpec) (*nestlet.Client, string, func(), error) {
	dir, err := os.MkdirTemp("", "nestlet-")
	if err != nil {
		return nil, "", nil, err
	}
	socket := filepath.Join(dir, "host.sock")
	body := map[string]any{"socket": socket}
	for key, value := range spec.config {
		body[key] = value
	}
	data, err := json.Marshal(body)
	if err != nil {
		_ = os.RemoveAll(dir)
		return nil, "", nil, err
	}
	config := filepath.Join(dir, "host.json")
	if err := os.WriteFile(config, data, 0o600); err != nil {
		_ = os.RemoveAll(dir)
		return nil, "", nil, err
	}
	cmd := exec.Command(spec.executable, config)
	cmd.Env = append(os.Environ(), "XDG_DATA_HOME="+spec.dataHome)
	cmd.SysProcAttr = &syscall.SysProcAttr{Setpgid: true} // a guest runner the host starts goes with it
	if err := cmd.Start(); err != nil {
		_ = os.RemoveAll(dir)
		return nil, "", nil, err
	}
	exited := make(chan struct{})
	go func() { _ = cmd.Wait(); close(exited) }()
	terminate := func() {
		select {
		case <-exited:
		default:
			_ = syscall.Kill(-cmd.Process.Pid, syscall.SIGTERM) // the host stops its machines and exits
			select {
			case <-exited:
			case <-time.After(10 * time.Second):
			}
		}
		_ = syscall.Kill(-cmd.Process.Pid, syscall.SIGKILL) // whatever the host left running
		<-exited
		_ = os.RemoveAll(dir)
	}
	deadline := time.After(20 * time.Second)
	for {
		if conn, err := net.Dial("unix", socket); err == nil {
			_ = conn.Close()
			break
		}
		select {
		case <-exited:
			terminate()
			return nil, "", nil, errors.New("nestlet-host exited during startup")
		case <-deadline:
			terminate()
			return nil, "", nil, errors.New("nestlet-host did not create its socket")
		case <-ctx.Done():
			terminate()
			return nil, "", nil, ctx.Err()
		case <-time.After(50 * time.Millisecond):
		}
	}
	client, err := nestlet.Dial(socket)
	if err != nil {
		terminate()
		return nil, "", nil, err
	}
	return client, socket, terminate, nil
}
