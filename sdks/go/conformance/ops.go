package main

import (
	"context"
	"fmt"

	nestlet "github.com/Luqueee/nestlet/sdks/go/src"
)

// The Go SDK as the scenarios see it: each neutral operation name mapped to a call of the public
// SDK. Nothing here reaches below the exported surface.

type args map[string]any

func (a args) str(k string) string { s, _ := a[k].(string); return s }
func (a args) u64(k string) uint64 { f, _ := a[k].(float64); return uint64(f) }
func (a args) u32(k string) uint32 { return uint32(a.u64(k)) }
func (a args) obj(k string) args   { m, _ := a[k].(map[string]any); return m }
func (a args) has(k string) bool   { _, ok := a[k]; return ok }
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

// networkPlan is the `network` of a start step: "dhcp" or {mode, bridge?, address?, gateway?, dns?}.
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

func start(ctx context.Context, c *nestlet.Client, a args) (any, error) {
	b := c.Builder(a.str("name"))
	if a.has("system") {
		b.System(systemRef(a["system"]))
	}
	if a.has("image") {
		b.Image(imageRef(a["image"]))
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
		b.Mount(volumeRef(mount["volume"]), mount.str("path"))
	}
	return b.Start(ctx)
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

func forkOptions(a args) *nestlet.ForkOptions {
	o := a.obj("options")
	return &nestlet.ForkOptions{Name: o.str("name"), Cpus: o.u32("cpus"), MemoryMiB: o.u32("memoryMiB")}
}

func operations() map[string]operation {
	return map[string]operation{
		"negotiate": func(ctx context.Context, c *nestlet.Client, _ args, _ any) (any, error) { return c.Negotiate(ctx) },
		"openDisk": func(ctx context.Context, c *nestlet.Client, a args, _ any) (any, error) {
			return c.OpenDisk(ctx, a.str("id"))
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
		"destroy": settled(func(ctx context.Context, m *nestlet.Machine, _ args) error { return m.Destroy(ctx) }),
		"restart": settled(func(ctx context.Context, m *nestlet.Machine, a args) error {
			return m.Restart(ctx, &nestlet.RestartOptions{StartTimeoutMs: a.obj("options").u32("startTimeoutMs")})
		}),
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
			if m, ok := on.(*nestlet.Machine); ok {
				return m.Fork(ctx, forkOptions(a))
			}
			return c.Fork(ctx, machineRef(a["source"]), forkOptions(a))
		},
		"snapshot": func(ctx context.Context, _ *nestlet.Client, a args, on any) (any, error) {
			return on.(*nestlet.Machine).Snapshot(ctx, a.str("name"), &nestlet.SnapshotOptions{TimeoutMs: a.obj("options").u32("timeoutMs")})
		},
		"commit": func(ctx context.Context, _ *nestlet.Client, a args, on any) (any, error) {
			return on.(*nestlet.Machine).Commit(ctx, a.str("tag"))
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
			return c.CreateVolume(ctx, a.str("name"), a.u64("sizeBytes"))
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
