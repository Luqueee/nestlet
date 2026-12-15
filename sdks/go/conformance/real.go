package main

import (
	"context"
	"fmt"
	"os"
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
// NESTLET_OCI_ARCHIVE is set, `oci_archive`.
func startReal(ctx context.Context, limits map[string]float64) (*runningHost, error) {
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
		"registries": []map[string]any{
			{"name": "docker.io", "endpoint": "registry-1.docker.io", "token_hosts": []string{"auth.docker.io"}},
		},
	}
	if disk := env("NESTLET_BUILD_DISK_ID"); disk != "" {
		system["build"] = map[string]any{"disk_id": disk, "memory_mib": 2048}
	}
	for key, value := range limits {
		system[key] = uint64(value)
	}
	client, err := nestlet.Launch(ctx, nestlet.HostConfig{
		Executable: env("NESTLET_HOST_BIN"),
		Assets: nestlet.HostAssets{
			Kernel: env("NESTLET_KERNEL"), Initramfs: env("NESTLET_INITRAMFS"), BootImage: env("NESTLET_BOOT_IMAGE"),
			BlankDisk: env("NESTLET_BLANK_DISK"), CacheDir: env("NESTLET_CACHE_DIR"),
		},
		Backend: nestlet.HostBackend{"kind": "qemu"},
		Images:  map[string]string{"image": env("NESTLET_IMAGE_DIR")},
		System:  system,
		// The lease and capacity values are left to the host's defaults on purpose: this run is the
		// end-to-end check that a launch with none of them starts.
	})
	if err != nil {
		return nil, fmt.Errorf("starting nestlet-host: %w", err)
	}
	fixtures := map[string]string{"system_disk": env("NESTLET_SYSTEM_DISK_ID")}
	if archive := env("NESTLET_OCI_ARCHIVE"); archive != "" {
		fixtures["oci_archive"] = archive
	}
	return &runningHost{client: client, fixtures: fixtures}, nil
}
