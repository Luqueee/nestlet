package main

import (
	"context"
	"errors"
	"os"
	"path/filepath"
	"regexp"
	"runtime"

	nestlet "github.com/Luqueee/nestlet/sdks/go/src"
)

// startEngine runs the SDK's own zero-argument client with no system install: an empty PATH and
// private XDG directories, the engine in NESTLET_ENGINE_DIR linked where the SDK looks for it.
// The host is the SDK's private one, so the scenario has no socket of its own to dial.
func startEngine(ctx context.Context, _ map[string]any) (*runningHost, error) {
	engine, archive := os.Getenv("NESTLET_ENGINE_DIR"), os.Getenv("NESTLET_OCI_ARCHIVE")
	if engine == "" || archive == "" {
		return nil, errors.New("the engine host needs NESTLET_ENGINE_DIR and NESTLET_OCI_ARCHIVE")
	}
	engine, err := filepath.Abs(engine)
	if err != nil {
		return nil, err
	}
	// The SDK selects its pinned version, which may differ from the host under test.
	_, source, _, ok := runtime.Caller(0)
	if !ok {
		return nil, errors.New("cannot locate the Go SDK engine pin")
	}
	pin, err := os.ReadFile(filepath.Join(filepath.Dir(source), "../src/engine_pin.go"))
	if err != nil {
		return nil, err
	}
	match := regexp.MustCompile(`(?m)^const engineVersion = "([^"]+)"$`).FindSubmatch(pin)
	if len(match) != 2 {
		return nil, errors.New("cannot read the Go SDK engine pin")
	}
	version := string(match[1])
	lab, err := os.MkdirTemp("", "ne-")
	if err != nil {
		return nil, err
	}
	fail := func(err error) (*runningHost, error) {
		_ = os.RemoveAll(lab)
		return nil, err
	}
	for name, sub := range map[string]string{"PATH": "path", "HOME": "home", "XDG_RUNTIME_DIR": "run", "XDG_DATA_HOME": "data", "XDG_STATE_HOME": "state", "XDG_CACHE_HOME": "cache"} {
		dir := filepath.Join(lab, sub)
		if err := os.Mkdir(dir, 0o700); err != nil {
			return fail(err)
		}
		os.Setenv(name, dir)
	}
	link := filepath.Join(lab, "cache", "nestlet", "engine", version)
	if err := os.MkdirAll(filepath.Dir(link), 0o700); err != nil {
		return fail(err)
	}
	if err := os.Symlink(engine, link); err != nil {
		return fail(err)
	}
	client, err := nestlet.Connect(ctx)
	if err != nil {
		return fail(err)
	}
	// stop removes the directory of the socket: a placeholder inside the lab.
	return &runningHost{
		client: client, socket: filepath.Join(lab, "none.sock"), terminate: func() error { return nil },
		fixtures: map[string]string{"oci_archive": archive},
	}, nil
}
