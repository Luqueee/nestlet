package main

import (
	"bytes"
	"context"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"io"
	"os"
	"os/signal"
	"strings"
	"syscall"
	"time"

	nestlet "github.com/Luqueee/nestlet/sdks/go/src"
)

// prepareFlags are the inputs of --prepare-guest; each falls back to its NESTLET_PREPARE_* variable.
// Nothing about the guest layout is assumed: the agent's guest path and every tool to verify are given.
type prepareFlags struct{ source, target, agent, guestAgent, role, tools *string }

func bindPrepareFlags() prepareFlags {
	str := func(name, env, usage string) *string {
		return flag.String(name, os.Getenv(env), "--prepare-guest: "+usage+" ("+env+")")
	}
	return prepareFlags{
		source:     str("source-disk", "NESTLET_PREPARE_SOURCE_DISK_ID", "id of the system disk to derive from"),
		target:     str("target-disk", "NESTLET_PREPARE_TARGET_DISK_ID", "id the sealed disk gets"),
		agent:      str("agent", "NESTLET_PREPARE_AGENT", "local path of the guest agent to install"),
		guestAgent: str("guest-agent", "NESTLET_PREPARE_GUEST_AGENT", "absolute guest path of the agent to replace"),
		role:       str("role", "NESTLET_PREPARE_ROLE", "label of the disk role (for example system or build), reported as is"),
		tools:      str("tools", "NESTLET_PREPARE_TOOLS", "comma-separated absolute guest paths that must be executable on the sealed disk after the new agent boots; the disk's other content is left alone"),
	}
}

// prepareSpec is a validated --prepare-guest request.
type prepareSpec struct {
	source, target, agent, guestAgent, role string
	tools                                   []string
}

func (f prepareFlags) spec() (*prepareSpec, error) {
	s := &prepareSpec{source: *f.source, target: *f.target, agent: *f.agent, guestAgent: *f.guestAgent, role: *f.role}
	for _, tool := range strings.Split(*f.tools, ",") {
		if tool = strings.TrimSpace(tool); tool != "" {
			s.tools = append(s.tools, tool)
		}
	}
	return s, s.validate()
}

func (s *prepareSpec) validate() error {
	for name, value := range map[string]string{"--source-disk": s.source, "--target-disk": s.target, "--agent": s.agent, "--guest-agent": s.guestAgent, "--role": s.role} {
		if value == "" {
			return fmt.Errorf("--prepare-guest needs %s (or its NESTLET_PREPARE_* variable)", name)
		}
	}
	if s.source == s.target {
		return errors.New("the target disk id must differ from the source: the configured disk is never replaced")
	}
	for _, path := range append([]string{s.guestAgent}, s.tools...) {
		if !strings.HasPrefix(path, "/") || strings.ContainsAny(path, "\x00\n") {
			return fmt.Errorf("guest path %q must be absolute and single-line", path)
		}
	}
	return nil
}

// prepared is what --prepare-guest prints (one JSON object on stdout) on success.
type prepared struct {
	DiskID      string `json:"disk_id"`
	ParentID    string `json:"parent_id,omitempty"`
	Digest      string `json:"digest"`
	Role        string `json:"role"`
	AgentSHA256 string `json:"agent_sha256"`
}

// prepareGuest derives target from source with the agent replaced, using the lab of the real tests
// (NESTLET_* variables). It never writes to source; the sealed target is verified by booting it again.
func prepareGuest(flags prepareFlags) (int, error) {
	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()
	spec, err := flags.spec()
	if err != nil {
		return 1, err
	}
	result, err := derive(ctx, spec)
	if err != nil {
		return 1, err
	}
	out, _ := json.Marshal(result)
	fmt.Println(string(out))
	return 0, nil
}

func derive(ctx context.Context, spec *prepareSpec) (result *prepared, err error) {
	if err := spec.validate(); err != nil {
		return nil, err
	}
	source, target, agentPath, role := spec.source, spec.target, spec.agent, spec.role
	agent, err := os.ReadFile(agentPath)
	if err != nil {
		return nil, fmt.Errorf("reading the agent: %w", err)
	}
	sum := sha256.Sum256(agent)
	want := hex.EncodeToString(sum[:])

	host, err := startReal(ctx, nil)
	if err != nil {
		return nil, err
	}
	var machines []*nestlet.Machine
	defer func() {
		// Runs even after cancellation: a leaked machine would keep its overlay in the store.
		cleanup, cancel := context.WithTimeout(context.WithoutCancel(ctx), 2*time.Minute)
		defer cancel()
		for _, m := range machines {
			err = errors.Join(err, wrap("destroying machine", m.Destroy(cleanup)))
		}
		err = errors.Join(err, wrap("closing host", host.client.Close()))
		host.terminate()
	}()
	start := func(disk nestlet.SystemDiskRef) (*nestlet.Machine, error) {
		m, err := host.client.Builder("").System(disk).Start(ctx)
		if m != nil {
			machines = append(machines, m)
		}
		return m, err
	}

	// 1. Boot a writable view of the source. Nothing is asked of its old agent but file access: a disk
	// whose agent predates it (for example without foreground processes) is exactly what is refreshed.
	work, err := start(nestlet.DiskID(source))
	if err != nil {
		return nil, fmt.Errorf("booting source disk %s: %w", source, err)
	}
	// 2. Upload replaces the file atomically (the running agent keeps its old inode until the reboot).
	if _, err := work.Files().Upload(ctx, agentPath, spec.guestAgent, &nestlet.FileWriteOptions{Mode: 0o755}); err != nil {
		var refused *nestlet.Error
		if errors.As(err, &refused) && refused.Kind == nestlet.KindUnsupportedCapability {
			return nil, fmt.Errorf("source disk %s: its agent has no file access (Capability::Files), so it cannot be refreshed in place; rebuild the disk with a current agent and configure that one (the original is untouched): %w", source, err)
		}
		return nil, fmt.Errorf("uploading the agent: %w", err)
	}
	if err := checkAgent(ctx, work, spec.guestAgent, want); err != nil {
		return nil, fmt.Errorf("after upload: %w", err)
	}
	// 3. Seal, then boot the sealed disk and verify what it contains.
	sealed, err := work.Seal(ctx, target)
	if err != nil {
		return nil, fmt.Errorf("sealing %s: %w", target, err)
	}
	// The host store has no delete: a failure from here on leaves `target` behind, which is why the
	// caller must give it a scratch store.
	check, err := start(sealed)
	if err != nil {
		return nil, fmt.Errorf("booting sealed disk %s: %w", sealed.ID, err)
	}
	if err := checkAgent(ctx, check, spec.guestAgent, want); err != nil {
		return nil, fmt.Errorf("sealed disk %s: %w", sealed.ID, err)
	}
	// Only the new agent is asked to run things: the tools are checked after it started.
	if err := checkTools(ctx, check, spec.tools); err != nil {
		return nil, fmt.Errorf("sealed disk %s lost tools: %w", sealed.ID, err)
	}
	return &prepared{DiskID: sealed.ID, ParentID: sealed.ParentID, Digest: sealed.Digest, Role: role, AgentSHA256: want}, nil
}

func wrap(what string, err error) error {
	if err == nil {
		return nil
	}
	return fmt.Errorf("%s: %w", what, err)
}

// checkTools fails naming every missing executable.
func checkTools(ctx context.Context, m *nestlet.Machine, tools []string) error {
	if len(tools) == 0 {
		return nil
	}
	script := `missing=; for f in "$@"; do [ -f "$f" ] && [ -x "$f" ] || missing="$missing $f"; done; [ -z "$missing" ] || { echo "$missing"; exit 1; }`
	argv := append([]string{"/bin/sh", "-c", script, "sh"}, tools...)
	res, err := m.Exec(ctx, nestlet.Argv(argv...), &nestlet.ExecOptions{TimeoutMs: 30000})
	if err != nil {
		return fmt.Errorf("checking tools: %w", err)
	}
	if res.ExitCode == nil || *res.ExitCode != 0 {
		return fmt.Errorf("missing executables:%s", strings.TrimRight(string(res.Stdout), "\n"))
	}
	return nil
}

// checkAgent compares the sha256 of the bytes read back from the guest with the local agent's.
func checkAgent(ctx context.Context, m *nestlet.Machine, guestPath, want string) error {
	data, err := m.Files().Read(ctx, guestPath, nil)
	if err != nil {
		return fmt.Errorf("reading %s back: %w", guestPath, err)
	}
	h := sha256.New()
	_, _ = io.Copy(h, bytes.NewReader(data))
	if got := hex.EncodeToString(h.Sum(nil)); got != want {
		return fmt.Errorf("%s has sha256 %s, expected %s", guestPath, got, want)
	}
	return nil
}
