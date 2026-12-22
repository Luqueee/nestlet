package main

import (
	"context"
	"errors"
	"os"
	"path/filepath"

	nestlet "github.com/Luqueee/nestlet/sdks/go/src"
)

// startEngine runs the SDK's embedded runtime with no system install and private XDG directories.
func startEngine(ctx context.Context, _ map[string]any) (*runningHost, error) {
	archive := os.Getenv("NESTLET_OCI_ARCHIVE")
	systemDiskImage := os.Getenv("NESTLET_TEST_SYSTEM_DISK")
	lab, err := os.MkdirTemp("", "ne-")
	if err != nil {
		return nil, err
	}
	type environmentValue struct {
		value string
		set   bool
	}
	previous := map[string]environmentValue{}
	restore := func() error {
		var err error
		for name, value := range previous {
			if value.set {
				err = errors.Join(err, os.Setenv(name, value.value))
			} else {
				err = errors.Join(err, os.Unsetenv(name))
			}
		}
		return err
	}
	fail := func(err error) (*runningHost, error) {
		return nil, errors.Join(err, restore(), os.RemoveAll(lab))
	}
	for name, sub := range map[string]string{"PATH": "path", "HOME": "home", "XDG_RUNTIME_DIR": "run", "XDG_DATA_HOME": "data", "XDG_STATE_HOME": "state", "XDG_CACHE_HOME": "cache"} {
		dir := filepath.Join(lab, sub)
		if err := os.Mkdir(dir, 0o700); err != nil {
			return fail(err)
		}
		value, set := os.LookupEnv(name)
		previous[name] = environmentValue{value, set}
		if err := os.Setenv(name, dir); err != nil {
			return fail(err)
		}
	}
	client, err := nestlet.Connect(ctx)
	if err != nil {
		return fail(err)
	}
	// stop removes the directory of the socket: a placeholder inside the lab.
	return &runningHost{
		client: client, socket: filepath.Join(lab, "none.sock"), terminate: restore,
		fixtures: map[string]string{"oci_archive": archive, "system_disk_image": systemDiskImage},
	}, nil
}
