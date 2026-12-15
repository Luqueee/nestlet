package main

import (
	"bytes"
	"compress/gzip"
	"context"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"

	nestlet "github.com/Luqueee/nestlet/sdks/go/src"
)

const mib = 1024 * 1024

// runningHost is a real nestlet-host over placeholder assets, with a stand-in for QEMU that exits at
// once: nothing boots, so only what the host decides on its own (catalog, volumes, refusals) is
// served. It approves the bridge `br0`, sets no default bridge and allows 64 MiB volumes.
type runningHost struct {
	client *nestlet.Client
	dir    string
	// fixtures are the values the host provides to `$fixture` (none on a fake host).
	fixtures map[string]string
}

func (h *runningHost) stop() {
	_ = h.client.Close()
	if h.dir != "" {
		_ = os.RemoveAll(h.dir)
	}
}

func startFake(ctx context.Context, bin string, limits map[string]float64) (*runningHost, error) {
	dir, err := os.MkdirTemp("", "nh-")
	if err != nil {
		return nil, err
	}
	fail := func(err error) (*runningHost, error) {
		_ = os.RemoveAll(dir)
		return nil, err
	}
	for _, name := range []string{"kernel", "initramfs", "boot", "blank", "ovmf-code", "ovmf-vars"} {
		if err := os.WriteFile(filepath.Join(dir, name), []byte("x"), 0o644); err != nil {
			return fail(err)
		}
	}
	for _, name := range []string{"cache", "empty"} {
		if err := os.Mkdir(filepath.Join(dir, name), 0o755); err != nil {
			return fail(err)
		}
	}
	if err := ociLayout(filepath.Join(dir, "image")); err != nil {
		return fail(err)
	}
	tool := filepath.Join(dir, "tool")
	if err := os.WriteFile(tool, []byte("#!/bin/sh\nexit 1\n"), 0o755); err != nil {
		return fail(err)
	}
	system := map[string]any{
		"store":            filepath.Join(dir, "system-disks"),
		"firmware":         map[string]string{"code": filepath.Join(dir, "ovmf-code"), "vars_template": filepath.Join(dir, "ovmf-vars")},
		"bridges":          []string{"br0"},
		"nat":              true,
		"max_volume_bytes": 64 * mib,
	}
	for key, value := range limits {
		system[key] = uint64(value)
	}
	client, err := nestlet.Launch(ctx, nestlet.HostConfig{
		Executable: bin,
		Assets: nestlet.HostAssets{
			Kernel: filepath.Join(dir, "kernel"), Initramfs: filepath.Join(dir, "initramfs"), BootImage: filepath.Join(dir, "boot"),
			BlankDisk: filepath.Join(dir, "blank"), CacheDir: filepath.Join(dir, "cache"),
		},
		Backend:    nestlet.HostBackend{"kind": "qemu", "qemu": tool, "qemu_img": tool},
		Images:     map[string]string{"img": filepath.Join(dir, "image"), "empty": filepath.Join(dir, "empty")},
		System:     system,
		LeaseMs:    1000,
		MaxRecords: 8,
		MaxActive:  2,
	})
	if err != nil {
		return fail(fmt.Errorf("starting nestlet-host: %w", err))
	}
	return &runningHost{client: client, dir: dir, fixtures: map[string]string{}}, nil
}

// ociLayout writes a valid single-layer linux/amd64 OCI layout whose layer is an empty tar.
func ociLayout(root string) error {
	blobs := filepath.Join(root, "blobs", "sha256")
	if err := os.MkdirAll(blobs, 0o755); err != nil {
		return err
	}
	sha := func(b []byte) string { s := sha256.Sum256(b); return hex.EncodeToString(s[:]) }
	var firstErr error
	put := func(b []byte) map[string]any {
		if err := os.WriteFile(filepath.Join(blobs, sha(b)), b, 0o644); err != nil && firstErr == nil {
			firstErr = err
		}
		return map[string]any{"digest": "sha256:" + sha(b), "size": len(b)}
	}
	merge := func(base, extra map[string]any) map[string]any {
		for k, v := range extra {
			base[k] = v
		}
		return base
	}
	tar := make([]byte, 1024)
	var zipped bytes.Buffer
	zw := gzip.NewWriter(&zipped)
	_, _ = zw.Write(tar)
	_ = zw.Close()
	layer := put(zipped.Bytes())
	config, _ := json.Marshal(map[string]any{
		"architecture": "amd64", "os": "linux", "config": map[string]any{},
		"rootfs": map[string]any{"type": "layers", "diff_ids": []string{"sha256:" + sha(tar)}},
	})
	cfg := put(config)
	manifestJSON, _ := json.Marshal(map[string]any{
		"schemaVersion": 2, "mediaType": "application/vnd.oci.image.manifest.v1+json",
		"config": merge(map[string]any{"mediaType": "application/vnd.oci.image.config.v1+json"}, cfg),
		"layers": []any{merge(map[string]any{"mediaType": "application/vnd.oci.image.layer.v1.tar+gzip"}, layer)},
	})
	manifest := put(manifestJSON)
	index, _ := json.Marshal(map[string]any{"schemaVersion": 2, "manifests": []any{merge(map[string]any{
		"mediaType": "application/vnd.oci.image.manifest.v1+json",
		"platform":  map[string]string{"architecture": "amd64", "os": "linux"},
	}, manifest)}})
	for name, body := range map[string][]byte{"oci-layout": []byte(`{"imageLayoutVersion":"1.0.0"}`), "index.json": index} {
		if err := os.WriteFile(filepath.Join(root, name), body, 0o644); err != nil {
			return err
		}
	}
	return firstErr
}
