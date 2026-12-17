package main

import (
	"context"
	"fmt"
	"os"
	"os/exec"
	"strings"

	nestlet "github.com/Luqueee/nestlet/sdks/go/src"
)

// The lab of the real tests: the same NESTLET_* variables as the TypeScript runner. The image
// scenarios assume an empty catalog (point NESTLET_IMAGE_DIR at an empty directory).
var labVariables = []string{
	"NESTLET_HOST_BIN", "NESTLET_KERNEL", "NESTLET_INITRAMFS", "NESTLET_BOOT_IMAGE", "NESTLET_BLANK_DISK",
	"NESTLET_CACHE_DIR", "NESTLET_IMAGE_DIR", "NESTLET_SYSTEM_DISK_STORE", "NESTLET_SYSTEM_DISK_ID",
	"NESTLET_OVMF_CODE", "NESTLET_OVMF_VARS",
}

// startReal starts a real host: Docker Hub as the one registry, and a build VM when
// NESTLET_BUILD_DISK_ID names its disk. It provides the fixtures `system_disk` and, when
// NESTLET_OCI_ARCHIVE is set, `oci_archive`. A scenario with `faults` in its system runs the
// host named by NESTLET_FAULT_HOST_BIN (built with `fault-injection`); the others keep NESTLET_HOST_BIN.
func startReal(ctx context.Context, limits map[string]any) (*runningHost, error) {
	var missing []string
	for _, name := range labVariables {
		if os.Getenv(name) == "" {
			missing = append(missing, name)
		}
	}
	if len(missing) > 0 {
		return nil, fmt.Errorf("the real host needs %s (README, \"Real-host tests\")", strings.Join(missing, ", "))
	}
	env := os.Getenv
	system := map[string]any{
		"store":        env("NESTLET_SYSTEM_DISK_STORE"),
		"firmware":     map[string]string{"code": env("NESTLET_OVMF_CODE"), "vars_template": env("NESTLET_OVMF_VARS")},
		"max_machines": uint64(4),
		"nat":          true, // user-mode NAT and its loopback forwards
		"registries": []map[string]any{
			{"name": "docker.io", "endpoint": "registry-1.docker.io", "token_hosts": []string{"auth.docker.io"}},
		},
	}
	if disk := env("NESTLET_BUILD_DISK_ID"); disk != "" {
		system["build"] = map[string]any{"disk_id": disk, "memory_mib": 2048}
	}
	for key, value := range limits {
		system[key] = setting(value)
	}
	images := map[string]string{"image": env("NESTLET_IMAGE_DIR")}
	var dir string
	if archive := env("NESTLET_OCI_ARCHIVE"); archive != "" {
		var err error
		dir, err = os.MkdirTemp("", "nestlet-configured-image-")
		if err != nil {
			return nil, err
		}
		if err := exec.CommandContext(ctx, "tar", "-xf", archive, "-C", dir).Run(); err != nil {
			_ = os.RemoveAll(dir)
			return nil, fmt.Errorf("extracting OCI fixture: %w", err)
		}
		images["fixture"] = dir
	}
	executable := env("NESTLET_HOST_BIN")
	if _, faulty := system["faults"]; faulty {
		executable = env("NESTLET_FAULT_HOST_BIN") // outcomeOf skipped the scenario when unset
	}
	client, socket, terminate, err := launchHost(ctx, nestlet.HostConfig{
		Executable: executable,
		Assets: nestlet.HostAssets{
			Kernel: env("NESTLET_KERNEL"), Initramfs: env("NESTLET_INITRAMFS"), BootImage: env("NESTLET_BOOT_IMAGE"),
			BlankDisk: env("NESTLET_BLANK_DISK"), CacheDir: env("NESTLET_CACHE_DIR"),
		},
		Backend: nestlet.HostBackend{"kind": "qemu"},
		Images:  images,
		System:  system,
		// The lease and capacity values are left to the host's defaults on purpose: this run is the
		// end-to-end check that a launch with none of them starts.
	})
	if err != nil {
		if dir != "" {
			_ = os.RemoveAll(dir)
		}
		return nil, fmt.Errorf("starting nestlet-host: %w", err)
	}
	fixtures := map[string]string{"system_disk": env("NESTLET_SYSTEM_DISK_ID")}
	if archive := env("NESTLET_OCI_ARCHIVE"); archive != "" {
		fixtures["oci_archive"] = archive
	}
	if bin := env("NESTLET_FAULT_HOST_BIN"); bin != "" {
		fixtures["fault_host"] = bin
	}
	return &runningHost{client: client, socket: socket, terminate: terminate, dir: dir, fixtures: fixtures}, nil
}
