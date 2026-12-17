package real

import (
	"bufio"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"github.com/Luqueee/nestlet/sdks/go/src"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

func TestManagedLocalReal(t *testing.T) {
	if os.Getenv("NESTLET_REAL_MANAGED") != "1" {
		t.Skip("requires an explicitly configured real host and QEMU/KVM")
	}
	required := func(name string) string {
		t.Helper()
		value := os.Getenv(name)
		if value == "" {
			t.Fatalf("%s is required", name)
		}
		return value
	}
	cache := required("NESTLET_CACHE_DIR")
	dir, err := os.MkdirTemp(cache, "managed-go-test-")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() {
		if t.Failed() {
			t.Logf("retained managed test directory: %s", dir)
			return
		}
		if err := os.RemoveAll(dir); err != nil {
			t.Errorf("remove test directory: %v", err)
		}
	})
	if err := os.Symlink(required("NESTLET_HOST_BIN"), filepath.Join(dir, "nestlet-host")); err != nil {
		t.Fatal(err)
	}
	profile := map[string]any{
		"assets": map[string]any{
			"kernel": required("NESTLET_KERNEL"), "initramfs": required("NESTLET_INITRAMFS"),
			"boot_image": required("NESTLET_BOOT_IMAGE"), "blank_disk": required("NESTLET_BLANK_DISK"), "cache_dir": cache,
		},
		"backend": map[string]any{"kind": "qemu"},
		"images":  map[string]any{"image": required("NESTLET_IMAGE_DIR")},
		"system": map[string]any{
			"store":        required("NESTLET_SYSTEM_DISK_STORE"),
			"firmware":     map[string]any{"code": required("NESTLET_OVMF_CODE"), "vars_template": required("NESTLET_OVMF_VARS")},
			"max_machines": 2,
		},
		"lease_ms": 3000, "max_records": 128, "max_active": 16,
	}
	data, err := json.Marshal(profile)
	if err != nil {
		t.Fatal(err)
	}
	profilePath := filepath.Join(dir, "host.json")
	if err := os.WriteFile(profilePath, data, 0o600); err != nil {
		t.Fatal(err)
	}
	t.Setenv("PATH", dir+string(os.PathListSeparator)+os.Getenv("PATH"))
	t.Setenv("TMPDIR", dir)
	t.Setenv("NESTLET_CONFIG", profilePath)
	ctx, cancel := context.WithTimeout(context.Background(), 2*time.Minute)
	defer cancel()
	machine, err := nestlet.StartSystem(ctx, required("NESTLET_SYSTEM_DISK_ID"))
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() {
		if machine != nil {
			cleanupCtx, stop := context.WithTimeout(context.Background(), 30*time.Second)
			defer stop()
			if err := machine.Destroy(cleanupCtx); err != nil {
				t.Errorf("destroy: %v", err)
			}
		}
	})
	result, err := machine.Exec(ctx, nestlet.Argv("uname", "-s"), nil)
	if err != nil {
		t.Fatal(err)
	}
	if result.ExitCode == nil || *result.ExitCode != 0 || string(result.Stdout) != "Linux\n" {
		t.Fatalf("unexpected result: %+v", result)
	}
	if err := machine.Destroy(ctx); err != nil {
		t.Fatal(err)
	}
	machine = nil
	client, err := nestlet.OpenLocal(ctx)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() {
		if client != nil {
			if err := client.Close(); err != nil {
				t.Errorf("close client: %v", err)
			}
		}
	})
	image, err := client.LoadImage(ctx, required("NESTLET_OCI_ARCHIVE"), nil)
	if err != nil {
		t.Fatal(err)
	}
	if err := client.Close(); err != nil {
		t.Fatal(err)
	}
	client = nil
	assets := profile["assets"].(map[string]any)
	assets["kernel"] = filepath.Join(dir, "missing-kernel")
	badProfile, err := json.Marshal(profile)
	if err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(profilePath, badProfile, 0o600); err != nil {
		t.Fatal(err)
	}
	machine, err = nestlet.Start(ctx, image.Digest)
	if err == nil {
		t.Fatal("expected a missing kernel to prevent startup")
	}
	if err := os.WriteFile(profilePath, data, 0o600); err != nil {
		t.Fatal(err)
	}
	machine, err = nestlet.Start(ctx, image.Digest)
	if err != nil {
		t.Fatal(err)
	}
	result, err = machine.Exec(ctx, nestlet.Argv("/workload", "context"), nil)
	if err != nil {
		t.Fatal(err)
	}
	if result.ExitCode == nil || *result.ExitCode != 0 {
		t.Fatalf("unexpected image result: %+v", result)
	}
	client, err = nestlet.OpenLocal(ctx)
	if err != nil {
		t.Fatal(err)
	}

	volumeName := fmt.Sprintf("managed-go-%d", os.Getpid())
	volume, err := client.CreateVolume(ctx, volumeName, 16<<20)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() {
		if volume != nil && client != nil {
			if _, err := client.RemoveVolume(context.Background(), volume); err != nil {
				t.Errorf("remove volume: %v", err)
			}
		}
	})
	child := exec.CommandContext(ctx, os.Args[0], "-test.run=^TestManagedLocalRealChild$")
	child.Env = append(os.Environ(), "NESTLET_MANAGED_CHILD=1", "NESTLET_CHILD_IMAGE="+image.Digest, "NESTLET_CHILD_VOLUME="+volumeName)
	stdin, err := child.StdinPipe()
	if err != nil {
		t.Fatal(err)
	}
	stdout, err := child.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	child.Stderr = os.Stderr
	if err := child.Start(); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() {
		if child.ProcessState == nil {
			_, _ = io.WriteString(stdin, "stop\n")
			_ = stdin.Close()
			if err := child.Wait(); err != nil {
				t.Errorf("child cleanup: %v", err)
			}
		}
	})
	line, err := bufio.NewReader(stdout).ReadString('\n')
	if err != nil || strings.TrimSpace(line) != "ready" {
		t.Fatalf("child did not start: %q, %v", line, err)
	}
	sockets, err := filepath.Glob(filepath.Join(dir, "nestlet-*", "host.sock"))
	if err != nil || len(sockets) != 2 {
		t.Fatalf("expected two managed hosts: %v, %v", sockets, err)
	}
	attached, err := nestlet.Dial(sockets[0])
	if err != nil {
		t.Fatal(err)
	}
	_, negotiateErr := attached.Negotiate(ctx)
	if err := errors.Join(negotiateErr, attached.Close()); err != nil {
		t.Fatal(err)
	}
	if _, err := machine.Exec(ctx, nestlet.Argv("/workload", "context"), nil); err != nil {
		t.Fatal(err)
	}
	_, _ = io.WriteString(stdin, "stop\n")
	_ = stdin.Close()
	if err := child.Wait(); err != nil {
		t.Fatal(err)
	}
	if _, err := client.RemoveVolume(ctx, volume); err != nil {
		t.Fatal(err)
	}
	volume = nil
	if err := client.Close(); err != nil {
		t.Fatal(err)
	}
	client = nil
	if err := machine.Destroy(ctx); err != nil {
		t.Fatal(err)
	}
	machine = nil
	sockets, err = filepath.Glob(filepath.Join(dir, "nestlet-*", "host.sock"))
	if err != nil || len(sockets) != 0 {
		t.Fatalf("managed hosts not cleaned: %v, %v", sockets, err)
	}
}

func TestManagedLocalRealChild(t *testing.T) {
	if os.Getenv("NESTLET_MANAGED_CHILD") != "1" {
		t.Skip("only started by TestManagedLocalReal")
	}
	ctx, cancel := context.WithTimeout(context.Background(), 2*time.Minute)
	defer cancel()
	client, err := nestlet.OpenLocal(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer func() {
		if err := client.Close(); err != nil {
			t.Errorf("close client: %v", err)
		}
	}()
	machine, err := nestlet.Start(ctx, os.Getenv("NESTLET_CHILD_IMAGE"))
	if err != nil {
		t.Fatal(err)
	}
	defer func() {
		if err := machine.Destroy(context.Background()); err != nil {
			t.Errorf("destroy: %v", err)
		}
	}()
	_, err = client.CreateVolume(ctx, os.Getenv("NESTLET_CHILD_VOLUME"), 16<<20)
	var refusal *nestlet.Error
	if !errors.As(err, &refusal) || refusal.Kind != nestlet.KindAlreadyExists {
		t.Fatalf("expected duplicate-volume refusal, got %v", err)
	}
	fmt.Println("ready")
	if _, err := bufio.NewReader(os.Stdin).ReadString('\n'); err != nil {
		t.Fatal(err)
	}
}
