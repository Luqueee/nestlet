package main

import (
	"bytes"
	"context"
	"fmt"
	"io"
	"net/http"
	"sync"
	"sync/atomic"
	"time"

	nestlet "github.com/Luqueee/nestlet/sdks/go/src"
	"github.com/Luqueee/nestlet/sdks/go/wire"
	"google.golang.org/grpc"
	"google.golang.org/grpc/credentials/insecure"
	"google.golang.org/grpc/status"
)

// The Go SDK as the scenarios see it: each neutral operation name mapped to a call of the public
// SDK. Nothing here reaches below the exported surface, except `machines.own` and `machines.ownership`,
// which read what the SDK leaves to the generated gRPC client.

type args map[string]any

func (a args) str(k string) string { s, _ := a[k].(string); return s }
func (a args) u64(k string) uint64 { f, _ := a[k].(float64); return uint64(f) }
func (a args) u32(k string) uint32 { return uint32(a.u64(k)) }
func (a args) obj(k string) args   { m, _ := a[k].(map[string]any); return m }
func (a args) has(k string) bool   { _, ok := a[k]; return ok }
func (a args) flag(k string) bool  { b, _ := a[k].(bool); return b }
func (a args) list(k string) []any { l, _ := a[k].([]any); return l }

func volumeRef(v any) nestlet.VolumeRef {
	switch x := v.(type) {
	case *nestlet.Volume:
		return x
	case string:
		return nestlet.VolumeName(x)
	}
	return nil
}

func imageRef(v any) nestlet.ImageRef {
	switch x := v.(type) {
	case *nestlet.Image:
		return x
	case *nestlet.BuiltImage:
		return &x.Image
	case string:
		return nestlet.ImageName(x)
	}
	return nil
}

func snapshotRef(v any) nestlet.SnapshotRef {
	switch x := v.(type) {
	case *nestlet.Snapshot:
		return x
	case string:
		return nestlet.SnapshotName(x)
	}
	return nil
}

func machineRef(v any) nestlet.MachineRef {
	switch x := v.(type) {
	case *nestlet.Machine:
		return x
	case string:
		return nestlet.MachineID(x)
	}
	return nil
}

// networkPlan is "dhcp" or {mode, bridge?, address?, gateway?, dns?}.
func networkPlan(v any) (nestlet.NetworkPlan, error) {
	if v == "dhcp" {
		return nestlet.Bridge("").DHCP()
	}
	n := args(v.(map[string]any))
	switch n.str("mode") {
	case "nat":
		return nestlet.NAT(), nil
	case "static":
		var dns []string
		for _, d := range n.list("dns") {
			dns = append(dns, d.(string))
		}
		return nestlet.Bridge(n.str("bridge")).Static(nestlet.StaticIPv4{Address: n.str("address"), Gateway: n.str("gateway"), DNS: dns})
	}
	return nestlet.Bridge(n.str("bridge")).DHCP()
}

// created starts a machine with `lease: true` or `detached: true` through the generated request: the
// builder has neither, and the host alone enforces them.
func created(ctx context.Context, c *nestlet.Client, a args) (any, error) {
	req := &wire.CreateMachineRequest{Name: a.str("name")}
	if a["lease"] == true {
		req.OwnershipMode = wire.OwnershipMode_OWNERSHIP_MODE_LEASE
	}
	if a["detached"] == true {
		req.OwnershipMode = wire.OwnershipMode_OWNERSHIP_MODE_DETACHED
	}
	switch s := a["system"].(type) {
	case string:
		req.DiskId = s
	case *nestlet.SystemDisk:
		req.DiskId = s.ID
	}
	switch i := a["image"].(type) {
	case string:
		req.Image = &wire.ImageRef{Reference: i}
	case *nestlet.Image:
		req.Image = &wire.ImageRef{HostId: i.HostID, Reference: i.Digest}
	case *nestlet.BuiltImage:
		req.Image = &wire.ImageRef{HostId: i.HostID, Reference: i.Digest}
	}
	if a.has("cpus") {
		cpus := a.u32("cpus")
		req.Cpus = &cpus
	}
	if a.has("memoryMiB") {
		memory := a.u32("memoryMiB")
		req.MemoryMib = &memory
	}
	return c.CreateMachine(ctx, req)
}

// listMachines reports how many machines the host lists, whether the walk came back in strictly
// ascending id order (each machine exactly once), and the entry of `id` when given.
func listMachines(ctx context.Context, c *nestlet.Client, a args) (any, error) {
	list, err := c.ListMachines(ctx)
	if err != nil {
		return nil, err
	}
	ordered, entry := true, any(nil)
	for i := range list {
		ordered = ordered && (i == 0 || list[i-1].ID < list[i].ID)
		if list[i].ID == a.str("id") {
			entry = &list[i]
		}
	}
	return map[string]any{"total": len(list), "ordered": ordered, "entry": entry}, nil
}

func start(ctx context.Context, c *nestlet.Client, a args) (any, error) {
	if a["lease"] == true || a["detached"] == true {
		return created(ctx, c, a)
	}
	b := c.Builder(a.str("name"))
	if a.has("system") {
		b.System(systemRef(a["system"]))
	}
	if a.has("image") {
		b.Image(imageRef(a["image"]))
	}
	if a.has("snapshot") {
		b.Snapshot(snapshotRef(a["snapshot"]))
	}
	if a.has("cpus") {
		b.Cpus(a.u32("cpus"))
	}
	if a.has("memoryMiB") {
		b.MemoryMiB(a.u32("memoryMiB"))
	}
	if a.has("networkTimeoutMs") {
		b.NetworkTimeoutMs(a.u32("networkTimeoutMs"))
	}
	if a.has("network") {
		plan, err := networkPlan(a["network"])
		if err != nil {
			return nil, err
		}
		b.Network(plan)
	}
	for _, m := range a.list("mounts") {
		mount := args(m.(map[string]any))
		b.Mount(volumeRef(mount["volume"]), mount.str("path"), &nestlet.MountOptions{
			ReadOnly: mount.flag("readOnly"), GuestUID: mount.u32("guestUid"), GuestGID: mount.u32("guestGid"),
		})
	}
	if a.has("forward") { // after the network: a forward needs a NAT plan
		b.Forward(a.u32("forward"))
	}
	return b.Start(ctx)
}

// runResult is what the `run` operation reports: how the process ended, what it wrote, and whether
// the runner killed it (then there is no exit).
type runResult struct {
	ExitCode *int32 `json:"exitCode"`
	Signal   *int32 `json:"signal"`
	Stdout   []byte `json:"stdout"`
	Stderr   []byte `json:"stderr"`
	Killed   bool   `json:"killed"`
}

// runProcess spawns a process, feeds `input` in order ({stdin}, {resize}, {eof}) and reads it to
// its end. `killAfterMs` closes the process through the SDK; any other failure stays a failure.
func runProcess(ctx context.Context, m interface {
	Spawn(context.Context, []string, *nestlet.ProcessOptions) (*nestlet.Process, error)
}, a args,
) (any, error) {
	o := a.obj("options")
	options := &nestlet.ProcessOptions{ImageDefault: o["imageDefault"] == true, Cwd: o.str("cwd"), User: o.str("user"), Stdin: a.has("input")}
	if t := o.obj("terminal"); t != nil {
		options.Terminal = &nestlet.TerminalSize{Rows: t.u32("rows"), Cols: t.u32("cols")}
	}
	if env := o.obj("env"); env != nil {
		options.Env = map[string]string{}
		for k, v := range env {
			options.Env[k] = v.(string)
		}
	}
	p, err := m.Spawn(ctx, argv(a["command"]), options)
	if err != nil {
		return nil, err
	}
	defer p.Close()
	var killed atomic.Bool
	if a.has("killAfterMs") {
		timer := time.AfterFunc(time.Duration(a.u64("killAfterMs"))*time.Millisecond, func() {
			killed.Store(true)
			p.Close()
		})
		defer timer.Stop()
	}
	stdout := newOutput()
	var stderr []byte
	var outErr, errErr, feedErr error
	var readers sync.WaitGroup
	readers.Add(3)
	go func() { defer readers.Done(); outErr = stdout.readFrom(p.Stdout()) }()
	go func() {
		defer readers.Done()
		if r := p.Stderr(); r != nil {
			stderr, errErr = io.ReadAll(r)
		}
	}()
	go func() { defer readers.Done(); feedErr = feed(p, stdout, a.list("input")) }()
	exit, err := p.Wait()
	readers.Wait()
	if err != nil {
		if killed.Load() {
			return runResult{Killed: true}, nil
		}
		return nil, err
	}
	if !killed.Load() {
		for _, e := range []error{outErr, errErr, feedErr} {
			if e != nil {
				return nil, e
			}
		}
	}
	return runResult{ExitCode: exit.Code, Signal: exit.Signal, Stdout: stdout.bytes(), Stderr: stderr}, nil
}

// afterBound is how long an input item's `after` text may take to show up in stdout.
const afterBound = 10 * time.Second

// output is the stdout read so far: appended as it arrives so that `feed` can wait on it.
type output struct {
	mu      sync.Mutex
	data    []byte
	ended   bool
	changed chan struct{} // closed and replaced on every append and at the end
}

func newOutput() *output { return &output{changed: make(chan struct{})} }

func (c *output) readFrom(r io.Reader) error {
	buf := make([]byte, 32*1024)
	for {
		n, err := r.Read(buf)
		c.mu.Lock()
		c.data = append(c.data, buf[:n]...)
		c.ended = err != nil
		close(c.changed)
		c.changed = make(chan struct{})
		c.mu.Unlock()
		if err != nil {
			if err == io.EOF {
				return nil
			}
			return err
		}
	}
}

func (c *output) bytes() []byte {
	c.mu.Lock()
	defer c.mu.Unlock()
	return c.data
}

// waitFor blocks until the output holds `text`; it fails when the output ends or `bound` passes first.
func (c *output) waitFor(text string, bound time.Duration) error {
	timer := time.NewTimer(bound)
	defer timer.Stop()
	for {
		c.mu.Lock()
		found, ended, changed, seen := bytes.Contains(c.data, []byte(text)), c.ended, c.changed, string(c.data)
		c.mu.Unlock()
		if found {
			return nil
		}
		if ended {
			return fmt.Errorf("stdout ended without %q; output so far %q", text, seen)
		}
		select {
		case <-changed:
		case <-timer.C:
			return fmt.Errorf("stdout did not contain %q within %s; output so far %q", text, bound, seen)
		}
	}
}

func feed(p *nestlet.Process, stdout *output, input []any) error {
	for _, item := range input {
		step := args(item.(map[string]any))
		if step.has("after") {
			if err := stdout.waitFor(step.str("after"), afterBound); err != nil {
				return err
			}
		}
		switch {
		case step.has("stdin"):
			data, _ := step["stdin"].([]byte)
			if s, ok := step["stdin"].(string); ok {
				data = []byte(s)
			}
			if _, err := p.Stdin().Write(data); err != nil {
				return err
			}
		case step.has("resize"):
			size := step.obj("resize")
			if err := p.Resize(size.u32("rows"), size.u32("cols")); err != nil {
				return err
			}
		default:
			if err := p.Stdin().Close(); err != nil {
				return err
			}
		}
	}
	return nil
}

func argv(v any) []string {
	var out []string
	for _, item := range v.([]any) {
		out = append(out, item.(string))
	}
	return out
}

// connection is the `connect` result: one HTTP request to a loopback endpoint.
type connection struct {
	Connected bool   `json:"connected"`
	Status    uint32 `json:"status,omitempty"`
	Body      string `json:"body,omitempty"`
}

// connect refuses nothing: a refused or silent endpoint is `connected: false`, which is what the
// scenario asserts about a released forward.
func connect(ctx context.Context, a args) (any, error) {
	timeout := time.Second
	if a.has("timeoutMs") {
		timeout = time.Duration(a.u64("timeoutMs")) * time.Millisecond
	}
	ctx, cancel := context.WithTimeout(ctx, timeout)
	defer cancel()
	request, err := http.NewRequestWithContext(ctx, http.MethodGet, fmt.Sprintf("http://%s:%d/", a.str("host"), a.u32("port")), nil)
	if err != nil {
		return nil, err
	}
	client := &http.Client{Transport: &http.Transport{DisableKeepAlives: true}}
	response, err := client.Do(request)
	if err != nil {
		return connection{}, nil
	}
	defer response.Body.Close()
	body, err := io.ReadAll(response.Body)
	if err != nil {
		return connection{}, nil
	}
	return connection{Connected: true, Status: uint32(response.StatusCode), Body: string(body)}, nil
}

func command(v any) nestlet.Command {
	if s, ok := v.(string); ok {
		return nestlet.Shell(s)
	}
	var argv []string
	for _, item := range v.([]any) {
		argv = append(argv, item.(string))
	}
	return nestlet.Argv(argv...)
}

func build(ctx context.Context, c *nestlet.Client, a args) (any, error) {
	options := &nestlet.BuildOptions{
		Context: a.str("context"), Network: a.str("network"), NoCache: a["cache"] == false, TimeoutMs: a.u32("timeoutMs"),
	}
	for _, p := range a.list("ignore") {
		options.Ignore = append(options.Ignore, p.(string))
	}
	if a.has("dockerfile") {
		return c.BuildImage(ctx, a.str("tag"), a.str("dockerfile"), options)
	}
	plan := a.obj("plan")
	steps := nestlet.From(imageRef(plan["base"]))
	for _, s := range plan.list("steps") {
		step := args(s.(map[string]any))
		switch {
		case step.has("run"):
			steps.Run(command(step["run"]))
		case step.has("env"):
			env := map[string]string{}
			for k, v := range step.obj("env") {
				env[k] = v.(string)
			}
			steps.Env(env)
		case step.has("workdir"):
			steps.Workdir(step.str("workdir"))
		default:
			steps.Copy(step.obj("copy").str("source"), step.obj("copy").str("destination"))
		}
	}
	return c.BuildPlan(ctx, a.str("tag"), steps, options)
}

type operation func(ctx context.Context, c *nestlet.Client, a args, on any) (any, error)

// settled is a machine operation that returns the machine: the state the host left it in.
func settled(run func(ctx context.Context, m *nestlet.Machine, a args) error) operation {
	return func(ctx context.Context, _ *nestlet.Client, a args, on any) (any, error) {
		m := on.(*nestlet.Machine)
		return m, run(ctx, m, a)
	}
}

func forkOptions(a args) (*nestlet.ForkOptions, error) {
	o := a.obj("options")
	options := &nestlet.ForkOptions{Name: o.str("name"), Cpus: o.u32("cpus"), MemoryMiB: o.u32("memoryMiB"), VolumeMode: nestlet.VolumeCheckpointMode(o.str("volumeMode"))}
	if o.has("network") {
		plan, err := networkPlan(o["network"])
		if err != nil {
			return nil, err
		}
		options.Network = &plan
	}
	return options, nil
}

// rawMachines is the generated gRPC client of the host at socket, for what the SDK leaves to it: the
// ownership mode of a machine and the owner stream of a machine that is not the caller's.
func rawMachines(socket string) (wire.MachinesServiceClient, func(), error) {
	conn, err := grpc.NewClient("unix:"+socket, grpc.WithTransportCredentials(insecure.NewCredentials()))
	if err != nil {
		return nil, nil, err
	}
	return wire.NewMachinesServiceClient(conn), func() { _ = conn.Close() }, nil
}

func operations(socket string) map[string]operation {
	return map[string]operation{
		"negotiate": func(ctx context.Context, c *nestlet.Client, _ args, _ any) (any, error) { return c.Negotiate(ctx) },
		"openDisk": func(ctx context.Context, c *nestlet.Client, a args, _ any) (any, error) {
			return c.OpenDisk(ctx, a.str("id"))
		},
		"disks.import": func(ctx context.Context, c *nestlet.Client, a args, _ any) (any, error) {
			return c.ImportSystemDisk(ctx, nestlet.SystemDiskSource{Path: a.str("path"), ID: a.str("id"), Role: a.str("role")})
		},
		"start":   func(ctx context.Context, c *nestlet.Client, a args, _ any) (any, error) { return start(ctx, c, a) },
		"inspect": settled(func(ctx context.Context, m *nestlet.Machine, _ args) error { return m.Refresh(ctx) }),
		"refresh": func(ctx context.Context, _ *nestlet.Client, _ args, on any) (any, error) {
			o := on.(*nestlet.MachineObserver)
			return o, o.Refresh(ctx)
		},
		"open": func(ctx context.Context, c *nestlet.Client, a args, _ any) (any, error) {
			return c.OpenMachine(ctx, a.str("id"))
		},
		"abandon": settled(func(_ context.Context, m *nestlet.Machine, _ args) error { m.Abandon(); return nil }),
		"stop":    settled(func(ctx context.Context, m *nestlet.Machine, _ args) error { return m.Stop(ctx) }),
		// On a handle, or by id: the release another client makes.
		"destroy": func(ctx context.Context, c *nestlet.Client, a args, on any) (any, error) {
			if m, ok := on.(*nestlet.Machine); ok {
				return m, m.Destroy(ctx)
			}
			_, err := c.DeleteMachine(ctx, a.str("id"))
			return nil, err
		},
		"restart": settled(func(ctx context.Context, m *nestlet.Machine, a args) error {
			return m.Restart(ctx, &nestlet.RestartOptions{StartTimeoutMs: a.obj("options").u32("startTimeoutMs")})
		}),
		"run": func(ctx context.Context, _ *nestlet.Client, a args, on any) (any, error) {
			if o, ok := on.(*nestlet.MachineObserver); ok {
				return runProcess(ctx, o, a)
			}
			return runProcess(ctx, on.(*nestlet.Machine), a)
		},
		"machines.list": func(ctx context.Context, c *nestlet.Client, a args, _ any) (any, error) {
			return listMachines(ctx, c, a)
		},
		// On a handle, or by id: what a second client of the host can do.
		"machines.renewLease": func(ctx context.Context, c *nestlet.Client, a args, on any) (any, error) {
			var reply *wire.Machine
			var err error
			if m, ok := on.(*nestlet.Machine); ok {
				reply, err = m.RenewLease(ctx)
			} else {
				reply, err = c.RenewMachineLease(ctx, a.str("id"))
			}
			if err != nil {
				return nil, err
			}
			return map[string]any{"leaseRemainingMs": reply.GetLeaseRemainingMs()}, nil
		},
		// The code the host answers an owner stream for the machine with; the stream is closed at once.
		"machines.own": func(ctx context.Context, _ *nestlet.Client, a args, _ any) (any, error) {
			raw, done, err := rawMachines(socket)
			if err != nil {
				return nil, err
			}
			defer done()
			ctx, cancel := context.WithCancel(ctx)
			defer cancel()
			stream, err := raw.OwnMachine(ctx, &wire.OwnMachineRequest{MachineId: a.str("id")})
			if err == nil {
				_, err = stream.Recv()
			}
			return map[string]any{"code": status.Code(err).String()}, nil
		},
		"machines.ownership": func(ctx context.Context, _ *nestlet.Client, a args, _ any) (any, error) {
			raw, done, err := rawMachines(socket)
			if err != nil {
				return nil, err
			}
			defer done()
			reply, err := raw.GetMachine(ctx, &wire.GetMachineRequest{MachineId: a.str("id")})
			if err != nil {
				return nil, err
			}
			return map[string]any{"ownershipMode": reply.GetOwnershipMode().String()}, nil
		},
		"machines.startWorkload": func(ctx context.Context, _ *nestlet.Client, a args, on any) (any, error) {
			var argv []string
			for _, value := range a.list("command") {
				argv = append(argv, value.(string))
			}
			return on.(*nestlet.Machine).StartWorkload(ctx, &wire.StartMachineWorkloadRequest{
				RequestId: a.str("requestId"), ImageDefault: !a.has("command"), Argv: argv,
			})
		},
		"machines.workload": func(ctx context.Context, _ *nestlet.Client, _ args, on any) (any, error) {
			workload := func(ctx context.Context) (*wire.WorkloadStatus, error) { return nil, nil }
			switch handle := on.(type) {
			case *nestlet.Machine:
				workload = handle.Workload
			case *nestlet.MachineObserver:
				workload = handle.Workload
			}
			status, err := workload(ctx)
			if err != nil || status == nil {
				return nil, err
			}
			result := map[string]any{"state": status.GetState().String()}
			if code, ok := status.GetExit().GetOutcome().(*wire.ProcessExit_Code); ok {
				result["exitCode"] = code.Code
			}
			return result, nil
		},
		"connect": func(ctx context.Context, _ *nestlet.Client, a args, _ any) (any, error) { return connect(ctx, a) },
		"exec": func(ctx context.Context, _ *nestlet.Client, a args, on any) (any, error) {
			o := a.obj("options")
			return on.(*nestlet.Machine).Exec(ctx, command(a["command"]), &nestlet.ExecOptions{TimeoutMs: o.u32("timeoutMs"), MaxOutputBytes: o.u32("maxOutputBytes")})
		},
		"files.read": func(ctx context.Context, _ *nestlet.Client, a args, on any) (any, error) {
			return on.(*nestlet.Machine).Files().Read(ctx, a.str("path"), &nestlet.FileReadOptions{MaxBytes: a.obj("options").u64("maxBytes")})
		},
		"files.write": func(ctx context.Context, _ *nestlet.Client, a args, on any) (any, error) {
			data, _ := a["data"].([]byte)
			if s, ok := a["data"].(string); ok {
				data = []byte(s)
			}
			return on.(*nestlet.Machine).Files().Write(ctx, a.str("path"), data, &nestlet.FileWriteOptions{Mode: a.obj("options").u32("mode")})
		},
		"seal": func(ctx context.Context, _ *nestlet.Client, a args, on any) (any, error) {
			return on.(*nestlet.Machine).Seal(ctx, a.str("diskId"))
		},
		"fork": func(ctx context.Context, c *nestlet.Client, a args, on any) (any, error) {
			options, err := forkOptions(a)
			if err != nil {
				return nil, err
			}
			if m, ok := on.(*nestlet.Machine); ok {
				return m.Fork(ctx, options)
			}
			return c.Fork(ctx, machineRef(a["source"]), options)
		},
		"snapshot": func(ctx context.Context, _ *nestlet.Client, a args, on any) (any, error) {
			return on.(*nestlet.Machine).Snapshot(ctx, a.str("name"), &nestlet.SnapshotOptions{Memory: a.obj("options").flag("memory"), TimeoutMs: a.obj("options").u32("timeoutMs"), VolumeMode: nestlet.VolumeCheckpointMode(a.obj("options").str("volumeMode"))})
		},
		"commit": func(ctx context.Context, _ *nestlet.Client, a args, on any) (any, error) {
			return on.(*nestlet.Machine).Commit(ctx, a.str("tag"))
		},
		"listSnapshots": func(ctx context.Context, c *nestlet.Client, _ args, _ any) (any, error) {
			return c.ListSnapshots(ctx)
		},
		"openSnapshot": func(ctx context.Context, c *nestlet.Client, a args, _ any) (any, error) {
			return c.OpenSnapshot(ctx, snapshotRef(a["snapshot"]))
		},
		"removeSnapshot": func(ctx context.Context, c *nestlet.Client, a args, _ any) (any, error) {
			return c.RemoveSnapshot(ctx, snapshotRef(a["snapshot"]))
		},
		"restore": func(ctx context.Context, c *nestlet.Client, a args, _ any) (any, error) {
			return c.Restore(ctx, snapshotRef(a["snapshot"]), &nestlet.RestoreOptions{Name: a.obj("options").str("name"), StartTimeoutMs: a.obj("options").u32("startTimeoutMs")})
		},
		"createVolume": func(ctx context.Context, c *nestlet.Client, a args, _ any) (any, error) {
			return c.CreateVolume(ctx, a.str("name"), &nestlet.VolumeOptions{Path: a.str("path")})
		},
		"openVolume": func(ctx context.Context, c *nestlet.Client, a args, _ any) (any, error) {
			return c.OpenVolume(ctx, volumeRef(a["volume"]))
		},
		"removeVolume": func(ctx context.Context, c *nestlet.Client, a args, _ any) (any, error) {
			return c.RemoveVolume(ctx, volumeRef(a["volume"]))
		},
		"images.load": func(ctx context.Context, c *nestlet.Client, a args, _ any) (any, error) {
			return c.LoadImage(ctx, a.str("path"), &nestlet.LoadImageOptions{Tag: a.str("tag")})
		},
		"images.save": func(ctx context.Context, c *nestlet.Client, a args, _ any) (any, error) {
			return nil, c.SaveImage(ctx, imageRef(a["image"]), a.str("path"))
		},
		"images.list": func(ctx context.Context, c *nestlet.Client, _ args, _ any) (any, error) { return c.ListImages(ctx) },
		"images.inspect": func(ctx context.Context, c *nestlet.Client, a args, _ any) (any, error) {
			return c.InspectImage(ctx, imageRef(a["image"]))
		},
		"images.tag": func(ctx context.Context, c *nestlet.Client, a args, _ any) (any, error) {
			return c.TagImage(ctx, imageRef(a["image"]), a.str("tag"))
		},
		"images.remove": func(ctx context.Context, c *nestlet.Client, a args, _ any) (any, error) {
			return c.RemoveImage(ctx, imageRef(a["image"]))
		},
		"images.pull": func(ctx context.Context, c *nestlet.Client, a args, _ any) (any, error) {
			return c.PullImage(ctx, a.str("reference"), &nestlet.PullImageOptions{Platform: a.str("platform")})
		},
		"images.prune": func(ctx context.Context, c *nestlet.Client, _ args, _ any) (any, error) { return c.PruneImages(ctx) },
		"buildImage":   func(ctx context.Context, c *nestlet.Client, a args, _ any) (any, error) { return build(ctx, c, a) },
	}
}

// reportsCapability is whether the host reports a capability: a true flag, a nonzero limit or a
// non-empty list, by the snake_case name of the scenario.
func reportsCapability(capabilities *nestlet.HostCapabilities, name string) (bool, error) {
	v, ok := plain(capabilities).(map[string]any)[camel(name)]
	if !ok {
		return false, fmt.Errorf("unknown capability %s", name)
	}
	switch v := v.(type) {
	case bool:
		return v, nil
	case float64:
		return v != 0, nil
	case string:
		return v != "", nil
	case []any:
		return len(v) > 0, nil
	}
	return false, nil
}

func camel(snake string) string {
	out, up := []byte{}, false
	for i := range len(snake) {
		switch c := snake[i]; {
		case c == '_':
			up = true
		case up && c >= 'a' && c <= 'z':
			out, up = append(out, c-32), false
		default:
			out, up = append(out, c), false
		}
	}
	return string(out)
}

func systemRef(v any) nestlet.SystemDiskRef {
	switch x := v.(type) {
	case *nestlet.SystemDisk:
		return x
	case string:
		return nestlet.DiskID(x)
	}
	return nil
}
