package nestlet

import (
	"context"
	"encoding/json"
	"net"
	"os"
	"path/filepath"
	"testing"
)

func TestStartHostSendsOnlyTheLeaseAndCapacityValuesItWasGiven(t *testing.T) {
	read := func(cfg HostConfig) map[string]any {
		dir := t.TempDir()
		cfg.Executable = "/bin/true" // exits at once: startHost fails, the written file remains
		if _, err := startHost(context.Background(), cfg, dir, filepath.Join(dir, "host.sock")); err == nil {
			t.Fatal("a host that exited was accepted")
		}
		data, err := os.ReadFile(filepath.Join(dir, "host.json"))
		if err != nil {
			t.Fatal(err)
		}
		var body map[string]any
		if err := json.Unmarshal(data, &body); err != nil {
			t.Fatal(err)
		}
		return body
	}
	body := read(HostConfig{Images: map[string]string{"image": "/image"}})
	for _, key := range []string{"lease_ms", "max_records", "max_active"} {
		if _, ok := body[key]; ok {
			t.Fatalf("%s was sent although it was zero", key)
		}
	}
	body = read(HostConfig{LeaseMs: 5000, MaxRecords: 8, MaxActive: 2})
	if body["lease_ms"] != 5000.0 || body["max_records"] != 8.0 || body["max_active"] != 2.0 {
		t.Fatalf("explicit values lost: %v", body)
	}
	if _, ok := body["images"]; ok {
		t.Fatal("an empty catalog was sent")
	}
}

func TestCheckPermissionsRefusesAReachableLauncherDirectory(t *testing.T) {
	dir := t.TempDir()
	config, socket := filepath.Join(dir, "host.json"), filepath.Join(dir, "host.sock")
	if err := os.WriteFile(config, []byte("{}"), 0o600); err != nil {
		t.Fatal(err)
	}
	lis, err := net.Listen("unix", socket)
	if err != nil {
		t.Fatal(err)
	}
	defer lis.Close()
	if err := os.Chmod(socket, 0o600); err != nil {
		t.Fatal(err)
	}
	if err := os.Chmod(dir, 0o700); err != nil {
		t.Fatal(err)
	}
	if err := checkPermissions(dir, config, socket); err != nil {
		t.Fatalf("a private launcher was refused: %v", err)
	}
	if err := os.Chmod(dir, 0o755); err != nil {
		t.Fatal(err)
	}
	if err := checkPermissions(dir, config, socket); err == nil {
		t.Fatal("a world-readable directory was accepted")
	}
}
