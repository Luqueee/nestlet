package main

import (
	"context"
	"fmt"
	"os"
	"strings"
)

// The lab of the real tests: the same variables as the TypeScript runner (XDG_DATA_HOME is the
// install-shaped directory holding nestlet/guest/<version>/). The image
// scenarios assume an empty image catalog (an empty NESTLET_SYSTEM_DISK_STORE/images).
var labVariables = []string{
	"NESTLET_HOST_BIN", "XDG_DATA_HOME", "NESTLET_CACHE_DIR", "NESTLET_SYSTEM_DISK_STORE", "NESTLET_SYSTEM_DISK_ID",
	"NESTLET_OVMF_CODE", "NESTLET_OVMF_VARS",
}

// startReal starts a real host with the default registry policy, and a build VM when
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
	config := map[string]any{
		"backend":      map[string]string{"kind": "qemu"},
		"cache_dir":    env("NESTLET_CACHE_DIR"),
		"store":        env("NESTLET_SYSTEM_DISK_STORE"),
		"firmware":     map[string]string{"code": env("NESTLET_OVMF_CODE"), "vars_template": env("NESTLET_OVMF_VARS")},
		"max_machines": uint64(4),
		"nat":          true, // user-mode NAT and its loopback forwards
	}
	if disk := env("NESTLET_BUILD_DISK_ID"); disk != "" {
		config["build"] = map[string]any{"disk_id": disk, "memory_mib": 2048}
	}
	for key, value := range limits {
		config[key] = setting(value)
	}
	executable := env("NESTLET_HOST_BIN")
	if _, faulty := config["faults"]; faulty {
		executable = env("NESTLET_FAULT_HOST_BIN") // outcomeOf skipped the scenario when unset
	}
	// The lease and capacity values are left to the host's defaults on purpose: this run is the
	// end-to-end check that a host with none of them starts.
	spec := hostSpec{executable: executable, config: config, dataHome: env("XDG_DATA_HOME")}
	client, socket, terminate, err := launchHost(ctx, spec)
	if err != nil {
		return nil, fmt.Errorf("starting nestlet-host: %w", err)
	}
	fixtures := map[string]string{"system_disk": env("NESTLET_SYSTEM_DISK_ID")}
	if archive := env("NESTLET_OCI_ARCHIVE"); archive != "" {
		fixtures["oci_archive"] = archive
	}
	if bin := env("NESTLET_FAULT_HOST_BIN"); bin != "" {
		fixtures["fault_host"] = bin
	}
	return &runningHost{client: client, socket: socket, terminate: terminate, spec: &spec, fixtures: fixtures}, nil
}
