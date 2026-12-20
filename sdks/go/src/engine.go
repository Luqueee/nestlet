package nestlet

import (
	"archive/tar"
	"compress/gzip"
	"context"
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"fmt"
	"io"
	"net/http"
	"os"
	"path/filepath"
	"strings"
)

const (
	maxEngineDownload  = 1 << 30
	maxEngineExtracted = 8 << 30
)

// Test seams.
var (
	engineDigest = engineSHA256
	engineClient = http.DefaultClient
	engineURL    = func(version string) string {
		return "https://github.com/Luqueee/nestlet/releases/download/v" + version + "/nestlet-engine-" + version + "-x86_64-linux.tar.gz"
	}
)

// ensureEngine returns the engine directory of the pinned version, downloading and extracting it
// into the user cache on first use. The archive is checked against the pinned digest before
// anything is extracted.
func ensureEngine(ctx context.Context) (string, error) {
	cache, err := os.UserCacheDir()
	if err != nil {
		return "", err
	}
	root := filepath.Join(cache, "nestlet", "engine")
	final := filepath.Join(root, engineVersion)
	if engineReady(final) {
		return final, nil
	}
	if engineDigest == "" {
		return "", errors.New("this SDK build pins no engine, so none can be downloaded")
	}
	if err := os.MkdirAll(root, 0o700); err != nil {
		return "", err
	}
	url := engineURL(engineVersion)
	archive, err := downloadEngine(ctx, root, url)
	if err != nil {
		return "", err
	}
	defer os.Remove(archive)
	staging, err := os.MkdirTemp(root, ".extract-")
	if err != nil {
		return "", err
	}
	defer os.RemoveAll(staging) // a no-op once renamed into place
	if err := extractEngine(archive, staging); err != nil {
		return "", fmt.Errorf("extracting %s: %w", url, err)
	}
	if !engineReady(staging) {
		return "", fmt.Errorf("%s holds no bin/nestlet-host", url)
	}
	if err := os.Chmod(staging, 0o755); err != nil {
		return "", err
	}
	if err := os.Rename(staging, final); err != nil && !engineReady(final) { // else another process won
		return "", err
	}
	return final, nil
}

func engineReady(dir string) bool {
	info, err := os.Stat(filepath.Join(dir, "bin", "nestlet-host"))
	return err == nil && info.Mode().IsRegular()
}

// downloadEngine streams the release to a file in dir and returns its path once the SHA-256 matches the pin.
func downloadEngine(ctx context.Context, dir, url string) (string, error) {
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, url, nil)
	if err != nil {
		return "", err
	}
	resp, err := engineClient.Do(req)
	if err != nil {
		return "", fmt.Errorf("downloading %s: %w", url, err)
	}
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		return "", fmt.Errorf("downloading %s: %s", url, resp.Status)
	}
	file, err := os.CreateTemp(dir, ".download-")
	if err != nil {
		return "", err
	}
	fail := func(err error) (string, error) {
		_ = file.Close()
		_ = os.Remove(file.Name())
		return "", err
	}
	hash := sha256.New()
	n, err := io.Copy(io.MultiWriter(file, hash), io.LimitReader(resp.Body, maxEngineDownload+1))
	if err != nil {
		return fail(fmt.Errorf("downloading %s: %w", url, err))
	}
	if n > maxEngineDownload {
		return fail(fmt.Errorf("%s is larger than %d bytes", url, maxEngineDownload))
	}
	if got := hex.EncodeToString(hash.Sum(nil)); !strings.EqualFold(got, engineDigest) {
		return fail(fmt.Errorf("%s has SHA-256 %s, expected %s", url, got, engineDigest))
	}
	if err := file.Close(); err != nil {
		return fail(err)
	}
	return file.Name(), nil
}

// extractEngine unpacks regular files and directories only, under dest.
func extractEngine(archive, dest string) error {
	file, err := os.Open(archive)
	if err != nil {
		return err
	}
	defer file.Close()
	zr, err := gzip.NewReader(file)
	if err != nil {
		return err
	}
	tr := tar.NewReader(zr)
	var total int64
	for {
		header, err := tr.Next()
		if err == io.EOF {
			return nil
		}
		if err != nil {
			return err
		}
		if !filepath.IsLocal(header.Name) {
			return fmt.Errorf("unsafe entry %q", header.Name)
		}
		target := filepath.Join(dest, header.Name)
		switch header.Typeflag {
		case tar.TypeDir:
			err = os.MkdirAll(target, 0o755)
		case tar.TypeReg:
			if total += header.Size; header.Size < 0 || total > maxEngineExtracted {
				return errors.New("archive is larger than allowed")
			}
			err = writeEngineFile(tr, target, header.Mode&0o111 != 0)
		default:
			return fmt.Errorf("entry %q is not a regular file or directory", header.Name)
		}
		if err != nil {
			return err
		}
	}
}

func writeEngineFile(r io.Reader, target string, executable bool) error {
	if err := os.MkdirAll(filepath.Dir(target), 0o755); err != nil {
		return err
	}
	mode := os.FileMode(0o644)
	if executable {
		mode = 0o755
	}
	out, err := os.OpenFile(target, os.O_WRONLY|os.O_CREATE|os.O_EXCL, mode)
	if err != nil {
		return err
	}
	_, err = io.Copy(out, r)
	return errors.Join(err, out.Close())
}
