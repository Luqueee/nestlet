//go:build linux && amd64 && cgo

package real

import (
	"bufio"
	"context"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strconv"
	"strings"
	"testing"
	"time"

	nestlet "github.com/Luqueee/nestlet/sdks/go/src"
)

type process struct {
	parent int
	start  string
	state  string
	args   string
}

func processes() map[int]process {
	entries, _ := os.ReadDir("/proc")
	result := make(map[int]process)
	for _, entry := range entries {
		pid, err := strconv.Atoi(entry.Name())
		if err != nil {
			continue
		}
		stat, err := os.ReadFile(filepath.Join("/proc", entry.Name(), "stat"))
		if err != nil {
			continue
		}
		end := strings.LastIndexByte(string(stat), ')')
		if end < 0 {
			continue
		}
		fields := strings.Fields(string(stat[end+1:]))
		if len(fields) < 20 {
			continue
		}
		parent, err := strconv.Atoi(fields[1])
		if err != nil {
			continue
		}
		args, _ := os.ReadFile(filepath.Join("/proc", entry.Name(), "cmdline"))
		result[pid] = process{parent: parent, start: fields[19], state: fields[0], args: string(args)}
	}
	return result
}

func descendants(root int) map[int]process {
	all := processes()
	found := make(map[int]process)
	for changed := true; changed; {
		changed = false
		for pid, p := range all {
			if _, ok := found[pid]; ok {
				continue
			}
			_, parentFound := found[p.parent]
			if p.parent == root || parentFound {
				found[pid] = p
				changed = true
			}
		}
	}
	return found
}

// Run with NESTLET_GO_EMBEDDED_TEST=1 and NESTLET_OCI_ARCHIVE on a KVM host.
func TestEmbeddedSIGKILLStopsVMAndShare(t *testing.T) {
	if os.Getenv("NESTLET_SIGKILL_CHILD") == "1" {
		ctx, cancel := context.WithTimeout(context.Background(), 2*time.Minute)
		defer cancel()
		client, err := nestlet.Connect(ctx)
		if err != nil {
			t.Fatal(err)
		}
		image, err := client.LoadImage(ctx, os.Getenv("NESTLET_OCI_ARCHIVE"), nil)
		if err != nil {
			t.Fatal(err)
		}
		volume, err := client.CreateVolume(ctx, "sigkill", nil)
		if err != nil {
			t.Fatal(err)
		}
		_, err = client.Builder("sigkill").Image(image).Cpus(1).MemoryMiB(512).Mount(volume, "/data", nil).Start(ctx)
		if err != nil {
			t.Fatal(err)
		}
		fmt.Println("ready")
		for {
			time.Sleep(time.Hour)
		}
	}
	if os.Getenv("NESTLET_GO_EMBEDDED_TEST") != "1" || os.Getenv("NESTLET_OCI_ARCHIVE") == "" {
		t.Skip("requires embedded engine, NESTLET_OCI_ARCHIVE and KVM")
	}
	ctx, cancel := context.WithTimeout(context.Background(), 2*time.Minute)
	defer cancel()
	child := exec.CommandContext(ctx, os.Args[0], "-test.run=^TestEmbeddedSIGKILLStopsVMAndShare$")
	child.Env = append(os.Environ(), "NESTLET_SIGKILL_CHILD=1")
	child.Stderr = os.Stderr
	stdout, err := child.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	if err := child.Start(); err != nil {
		t.Fatal(err)
	}
	defer func() {
		if child.ProcessState == nil {
			_ = child.Process.Kill()
			_ = child.Wait()
		}
	}()
	line, err := bufio.NewReader(stdout).ReadString('\n')
	if err != nil || strings.TrimSpace(line) != "ready" {
		t.Fatalf("child did not start a machine: %q, %v", line, err)
	}
	live := descendants(child.Process.Pid)
	var qemu, share bool
	for _, p := range live {
		qemu = qemu || strings.Contains(p.args, "qemu-system-x86_64")
		share = share || strings.Contains(p.args, "virtiofsd")
	}
	if !qemu || !share {
		t.Fatalf("expected QEMU and virtiofsd descendants, got %+v", live)
	}
	if err := child.Process.Kill(); err != nil {
		t.Fatal(err)
	}
	_ = child.Wait()
	deadline := time.Now().Add(10 * time.Second)
	for {
		current := processes()
		var remaining []int
		for pid, original := range live {
			if p, ok := current[pid]; ok && p.start == original.start && p.state != "Z" && p.state != "X" {
				remaining = append(remaining, pid)
			}
		}
		if len(remaining) == 0 {
			return
		}
		if time.Now().After(deadline) {
			t.Fatalf("processes survived SIGKILL: %v", remaining)
		}
		time.Sleep(25 * time.Millisecond)
	}
}

// Run with NESTLET_GO_EMBEDDED_TEST=1 and NESTLET_OCI_ARCHIVE on a KVM host.
func TestEmbeddedDiskSnapshotOutlivesItsRuntime(t *testing.T) {
	if os.Getenv("NESTLET_GO_EMBEDDED_TEST") != "1" || os.Getenv("NESTLET_OCI_ARCHIVE") == "" {
		t.Skip("requires embedded engine, NESTLET_OCI_ARCHIVE and KVM")
	}
	ctx, cancel := context.WithTimeout(context.Background(), 2*time.Minute)
	defer cancel()
	dir := filepath.Join(t.TempDir(), "data")
	connect := func() *nestlet.Client {
		client, err := nestlet.Connect(ctx, nestlet.DataDir(dir))
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { _ = client.Close() })
		return client
	}
	first := connect()
	image, err := first.LoadImage(ctx, os.Getenv("NESTLET_OCI_ARCHIVE"), nil)
	if err != nil {
		t.Fatal(err)
	}
	machine, err := first.Builder("source").Image(image).Start(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := machine.Files().Write(ctx, "/kept", []byte("kept"), nil); err != nil {
		t.Fatal(err)
	}
	saved, err := machine.Snapshot(ctx, "ready", nil)
	if err != nil {
		t.Fatal(err)
	}
	if err := first.Close(); err != nil {
		t.Fatal(err)
	}

	second := connect()
	listed, err := second.ListSnapshots(ctx)
	if err != nil || len(listed) != 1 || listed[0].ID != saved.ID || listed[0].ContainsMemory {
		t.Fatalf("expected the disk snapshot, got %+v, %v", listed, err)
	}
	copied, err := second.Builder("copy").Snapshot(&listed[0]).Start(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if got, err := copied.Files().Read(ctx, "/kept", nil); err != nil || string(got) != "kept" {
		t.Fatalf("expected the saved file, got %q, %v", got, err)
	}
	if _, err := second.RemoveSnapshot(ctx, &listed[0]); err != nil {
		t.Fatal(err)
	}
	if left, err := second.ListSnapshots(ctx); err != nil || len(left) != 0 {
		t.Fatalf("expected no snapshots, got %+v, %v", left, err)
	}
}
