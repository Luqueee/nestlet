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

// runningHost is a real nestletd over a placeholder install directory, with a stand-in for QEMU that exits at
// once: nothing boots, so only what the host decides on its own (catalog, volumes, refusals) is
// served. It approves the bridge `br0` and sets no default bridge.
type runningHost struct {
	client *nestlet.Client
	// restarted: `client` may still own machines that the earlier host destroyed when it ended, and
	// cannot confirm their cleanup.
	restarted bool
	// socket is the host's Unix socket: a second client of the scenario dials it.
	socket string
	// terminate ends the host this runner started; its error is a host that did not exit by
	// itself on SIGTERM with status 0. The directory of its socket and host.json outlives it.
	terminate func() error
	// spec starts the host again (host.restart); nil on a fake host.
	spec *hostSpec
	dir  string
	// fixtures are the values the host provides to `$fixture` (none on a fake host).
	fixtures map[string]string
}

func (h *runningHost) stop() error {
	closed := h.client.Close()
	if h.restarted {
		closed = nil
	}
	err := errors.Join(closed, h.terminate(), os.RemoveAll(filepath.Dir(h.socket)))
	if h.dir != "" {
		err = errors.Join(err, os.RemoveAll(h.dir))
	}
	return err
}

// restart ends the host with SIGTERM, requires a clean exit, and starts a new one on the same
// configuration, store, data directory and cache. The first client stays the caller's to close.
func (h *runningHost) restart(ctx context.Context) (*nestlet.Client, error) {
	if h.spec == nil {
		return nil, errors.New("host.restart needs a real host")
	}
	if err := h.terminate(); err != nil {
		return nil, err
	}
	h.restarted = true
	spec := *h.spec
	spec.dir = filepath.Dir(h.socket)
	_ = os.Remove(h.socket) // a host that exited cleanly removes it; a stale one would fool the wait
	client, _, terminate, err := launchHost(ctx, spec)
	if err != nil {
		h.terminate = func() error { return nil }
		return nil, fmt.Errorf("restarting nestletd: %w", err)
	}
	h.terminate = terminate
	return client, nil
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
	for _, name := range []string{"kernel", "initramfs.cpio.gz", "boot.qcow2", "blank.qcow2", "qboot.rom"} {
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
		"backend":   map[string]string{"kind": "qemu", "qemu": tool, "qemu_img": tool},
		"cache_dir": filepath.Join(dir, "cache"),
		"store":     filepath.Join(dir, "system-disks"),
		"firmware":  map[string]string{"code": filepath.Join(dir, "ovmf-code"), "vars_template": filepath.Join(dir, "ovmf-vars")},
		"bridges":   []string{"br0"},
		"nat":       true,
		"lease_ms":  1000,
	}
	for key, value := range limits {
		config[key] = setting(value)
	}
	client, socket, terminate, err := launchHost(ctx, hostSpec{executable: bin, config: config, dataHome: filepath.Join(dir, "data")})
	if err != nil {
		return fail(fmt.Errorf("starting nestletd: %w", err))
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
	// dir is an existing directory holding the socket and host.json (a restart); empty makes one.
	dir string
}

// launchHost starts a nestletd with a per-scenario host.json and keeps the socket and the host
// apart from the client: a scenario with two clients closes one and dials the other while the host
// stays. The SDK's private host has no such seam, and it may not grow a public API for tests.
func launchHost(ctx context.Context, spec hostSpec) (*nestlet.Client, string, func() error, error) {
	dir := spec.dir
	if dir == "" {
		var err error
		if dir, err = os.MkdirTemp("", "nestlet-"); err != nil {
			return nil, "", nil, err
		}
	}
	// A failed start leaves a directory it did not make to the host that owns it.
	discard := func() {
		if spec.dir == "" {
			_ = os.RemoveAll(dir)
		}
	}
	socket := filepath.Join(dir, "host.sock")
	body := map[string]any{"socket": socket}
	for key, value := range spec.config {
		body[key] = value
	}
	data, err := json.Marshal(body)
	if err != nil {
		discard()
		return nil, "", nil, err
	}
	config := filepath.Join(dir, "host.json")
	if err := os.WriteFile(config, data, 0o600); err != nil {
		discard()
		return nil, "", nil, err
	}
	cmd := exec.Command(spec.executable, config)
	cmd.Env = append(os.Environ(), "XDG_DATA_HOME="+spec.dataHome)
	cmd.SysProcAttr = &syscall.SysProcAttr{Setpgid: true} // a guest runner the host starts goes with it
	if err := cmd.Start(); err != nil {
		discard()
		return nil, "", nil, err
	}
	exited := make(chan struct{})
	var waited error
	go func() { waited = cmd.Wait(); close(exited) }()
	terminate := func() (err error) {
		select {
		case <-exited:
			err = fmt.Errorf("nestletd had already exited: %v", waited)
		default:
			_ = syscall.Kill(-cmd.Process.Pid, syscall.SIGTERM) // the host stops its machines and exits
			select {
			case <-exited:
				if waited != nil {
					err = fmt.Errorf("nestletd did not exit with status 0: %v", waited)
				}
			case <-time.After(10 * time.Second):
				err = errors.New("nestletd did not exit within 10 s of SIGTERM")
			}
		}
		_ = syscall.Kill(-cmd.Process.Pid, syscall.SIGKILL) // whatever the host left running
		<-exited
		return err
	}
	deadline := time.After(20 * time.Second)
	for {
		if conn, err := net.Dial("unix", socket); err == nil {
			_ = conn.Close()
			break
		}
		select {
		case <-exited:
			_ = terminate()
			discard()
			return nil, "", nil, errors.New("nestletd exited during startup")
		case <-deadline:
			_ = terminate()
			discard()
			return nil, "", nil, errors.New("nestletd did not create its socket")
		case <-ctx.Done():
			_ = terminate()
			discard()
			return nil, "", nil, ctx.Err()
		case <-time.After(50 * time.Millisecond):
		}
	}
	client, err := nestlet.Dial(socket)
	if err != nil {
		_ = terminate()
		discard()
		return nil, "", nil, err
	}
	return client, socket, terminate, nil
}
