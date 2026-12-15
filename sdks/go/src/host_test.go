package nestlet

import (
	"net"
	"os"
	"path/filepath"
	"testing"
)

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
