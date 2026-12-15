package nestlet

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"net"
	"os"
	"os/exec"
	"path/filepath"
	"syscall"
	"time"
)

// HostAssets are the files and directories a launched host boots guests from.
type HostAssets struct {
	Kernel    string `json:"kernel"`
	Initramfs string `json:"initramfs"`
	BootImage string `json:"boot_image"`
	BlankDisk string `json:"blank_disk"`
	CacheDir  string `json:"cache_dir"`
	MkfsExt4  string `json:"mkfs_ext4,omitempty"`
}

// HostBackend selects what runs the guests: `{"kind": "qemu", "qemu": ..., "qemu_img": ...}` or
// `{"kind": "vz", "helper": ...}`.
type HostBackend map[string]string

// HostConfig is the configuration of a nestlet-host that Launch starts. The names inside System
// are the host's own (`store`, `firmware`, `bridges`, `registries`, `build`, ...); the host
// refuses a configuration it does not accept.
type HostConfig struct {
	// Executable is the nestlet-host binary.
	Executable string `json:"-"`
	Assets     HostAssets
	Backend    HostBackend
	// Images maps the id of each image layout the host may serve to its directory; the host
	// refuses a configuration that names none.
	Images map[string]string
	// System is the section that makes the host serve machines; without it it serves none.
	System map[string]any
	// LeaseMs, MaxRecords and MaxActive are sent only when non-zero; the host then defaults them
	// to 3000 ms, 128 records and 16 active machines.
	LeaseMs    uint32
	MaxRecords uint32
	MaxActive  uint32
}

const maxConfigBytes = 64 * 1024

// socketWait bounds how long a launched host has to create its socket.
const socketWait = 20 * time.Second

// Launch starts a nestlet-host with cfg in a private temporary directory, waits for its socket and
// returns a client for it. Close stops the host and removes the directory.
func Launch(ctx context.Context, cfg HostConfig) (*Client, error) {
	dir, err := os.MkdirTemp("", "nestlet-")
	if err != nil {
		return nil, err
	}
	socket := filepath.Join(dir, "host.sock")
	host, err := startHost(ctx, cfg, dir, socket)
	if err != nil {
		_ = os.RemoveAll(dir)
		return nil, err
	}
	client, err := connect("unix:"+socket, func() error {
		err := host.terminate()
		return errors.Join(err, os.RemoveAll(dir))
	})
	if err != nil {
		_ = host.terminate()
		_ = os.RemoveAll(dir)
	}
	return client, err
}

func startHost(ctx context.Context, cfg HostConfig, dir, socket string) (*process, error) {
	body := map[string]any{"socket": socket, "assets": cfg.Assets, "backend": cfg.Backend}
	if len(cfg.Images) > 0 {
		body["images"] = cfg.Images
	}
	if cfg.System != nil {
		body["system"] = cfg.System
	}
	for key, value := range map[string]uint32{
		"lease_ms": cfg.LeaseMs, "max_records": cfg.MaxRecords, "max_active": cfg.MaxActive,
	} {
		if value != 0 {
			body[key] = value
		}
	}
	data, err := json.Marshal(body)
	if err != nil {
		return nil, err
	}
	if len(data) > maxConfigBytes {
		return nil, errors.New("nestlet: host configuration is too large")
	}
	path := filepath.Join(dir, "host.json")
	if err := os.WriteFile(path, data, 0o600); err != nil {
		return nil, err
	}
	// Its own process group: a guest runner the host starts goes with it.
	cmd := exec.Command(cfg.Executable, path)
	cmd.SysProcAttr = &syscall.SysProcAttr{Setpgid: true}
	if err := cmd.Start(); err != nil {
		return nil, err
	}
	host := &process{cmd: cmd, exited: make(chan struct{})}
	go func() {
		_ = cmd.Wait()
		close(host.exited)
	}()
	deadline := time.NewTimer(socketWait)
	defer deadline.Stop()
	for {
		if conn, err := net.Dial("unix", socket); err == nil {
			_ = conn.Close()
			if err := checkPermissions(dir, path, socket); err != nil {
				_ = host.terminate()
				return nil, err
			}
			return host, nil
		}
		select {
		case <-host.exited:
			return nil, errors.New("nestlet: host exited during startup")
		case <-deadline.C:
			_ = host.terminate()
			return nil, fmt.Errorf("nestlet: host did not create %s in %s", socket, socketWait)
		case <-ctx.Done():
			_ = host.terminate()
			return nil, ctx.Err()
		case <-time.After(25 * time.Millisecond):
		}
	}
}

// checkPermissions refuses a host whose socket, configuration or directory another user could
// reach: the directory and its files must be private to this user and the socket a socket.
func checkPermissions(dir, config, socket string) error {
	for _, want := range []struct {
		path string
		mode os.FileMode
	}{{dir, 0o700}, {config, 0o600}, {socket, 0o600}} {
		info, err := os.Lstat(want.path)
		if err != nil {
			return err
		}
		owner, ok := info.Sys().(*syscall.Stat_t)
		isSocket := want.path != socket || info.Mode()&os.ModeSocket != 0
		if !ok || int(owner.Uid) != os.Getuid() || info.Mode().Perm() != want.mode || !isSocket {
			return errors.New("nestlet: launcher permissions are invalid")
		}
	}
	return nil
}

type process struct {
	cmd    *exec.Cmd
	exited chan struct{}
}

// terminate asks the host to stop and, when it has not within a few seconds, kills its group.
func (p *process) terminate() error {
	select {
	case <-p.exited:
		return nil
	default:
	}
	_ = p.cmd.Process.Signal(syscall.SIGTERM)
	select {
	case <-p.exited:
		return nil
	case <-time.After(5 * time.Second):
		_ = syscall.Kill(-p.cmd.Process.Pid, syscall.SIGKILL)
		<-p.exited
		return errors.New("nestlet: host did not stop on SIGTERM and was killed")
	}
}
