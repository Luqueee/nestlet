package nestlet

import (
	"archive/tar"
	"bytes"
	"compress/gzip"
	"context"
	"crypto/sha256"
	"encoding/hex"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
)

type tarEntry struct {
	name, body string
	typ        byte
	mode       int64
}

func engineArchive(t *testing.T, entries ...tarEntry) []byte {
	t.Helper()
	var buf bytes.Buffer
	zw := gzip.NewWriter(&buf)
	tw := tar.NewWriter(zw)
	for _, e := range entries {
		typ := e.typ
		if typ == 0 {
			typ = tar.TypeReg
		}
		h := &tar.Header{Name: e.name, Typeflag: typ, Mode: e.mode, Size: int64(len(e.body))}
		if typ == tar.TypeSymlink {
			h.Linkname, h.Size = "/etc/passwd", 0
		}
		if err := tw.WriteHeader(h); err != nil {
			t.Fatal(err)
		}
		if h.Size > 0 {
			_, _ = tw.Write([]byte(e.body))
		}
	}
	if tw.Close() != nil || zw.Close() != nil {
		t.Fatal("closing archive")
	}
	return buf.Bytes()
}

var goodEntries = []tarEntry{
	{name: "bin/", typ: tar.TypeDir, mode: 0o755},
	{name: "bin/nestlet-host", body: "#!/bin/sh\n", mode: 0o755},
	{name: "NOTICE", body: "n", mode: 0o600},
}

// engineServer serves body and points the seams at it, with an empty cache.
func engineServer(t *testing.T, body []byte, digest string) (hits *atomic.Int32, cache string) {
	t.Helper()
	hits = new(atomic.Int32)
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		hits.Add(1)
		_, _ = w.Write(body)
	}))
	t.Cleanup(server.Close)
	oldDigest, oldClient, oldURL := engineDigest, engineClient, engineURL
	t.Cleanup(func() { engineDigest, engineClient, engineURL = oldDigest, oldClient, oldURL })
	engineDigest, engineClient = digest, server.Client()
	engineURL = func(string) string { return server.URL + "/engine.tar.gz" }
	cache = t.TempDir()
	t.Setenv("XDG_CACHE_HOME", cache)
	return hits, cache
}

func sum(b []byte) string { d := sha256.Sum256(b); return hex.EncodeToString(d[:]) }

func leftovers(t *testing.T, cache string) []string {
	t.Helper()
	entries, err := os.ReadDir(filepath.Join(cache, "nestlet", "engine"))
	if err != nil {
		t.Fatal(err)
	}
	var names []string
	for _, e := range entries {
		if e.Name() != engineVersion {
			names = append(names, e.Name())
		}
	}
	return names
}

func TestEngineDownloadsOnceAndThenWorksOffline(t *testing.T) {
	body := engineArchive(t, goodEntries...)
	hits, cache := engineServer(t, body, sum(body))
	dir, err := ensureEngine(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	if info, err := os.Stat(filepath.Join(dir, "bin/nestlet-host")); err != nil || info.Mode().Perm() != 0o755 {
		t.Fatalf("host binary: %v %v", info, err)
	}
	if info, _ := os.Stat(filepath.Join(dir, "NOTICE")); info.Mode().Perm() != 0o644 {
		t.Fatalf("NOTICE mode %v", info.Mode())
	}
	if l := leftovers(t, cache); len(l) != 0 {
		t.Fatalf("leftovers %v", l)
	}
	engineClient = &http.Client{Transport: failingTransport{}}
	if again, err := ensureEngine(context.Background()); err != nil || again != dir || hits.Load() != 1 {
		t.Fatalf("cached use: %q %v hits=%d", again, err, hits.Load())
	}
}

type failingTransport struct{}

func (failingTransport) RoundTrip(*http.Request) (*http.Response, error) { return nil, os.ErrClosed }

func TestEngineWrongDigestExtractsNothing(t *testing.T) {
	body := engineArchive(t, goodEntries...)
	_, cache := engineServer(t, body, strings.Repeat("0", 64))
	_, err := ensureEngine(context.Background())
	if err == nil || !strings.Contains(err.Error(), strings.Repeat("0", 64)) || !strings.Contains(err.Error(), "/engine.tar.gz") {
		t.Fatalf("got %v", err)
	}
	if l := leftovers(t, cache); len(l) != 0 {
		t.Fatalf("leftovers %v", l)
	}
	if _, err := os.Stat(filepath.Join(cache, "nestlet/engine", engineVersion)); err == nil {
		t.Fatal("extracted")
	}
}

func TestEngineConcurrentFirstUses(t *testing.T) {
	body := engineArchive(t, goodEntries...)
	_, cache := engineServer(t, body, sum(body))
	var wg sync.WaitGroup
	errs := make([]error, 4)
	for i := range errs {
		wg.Add(1)
		go func() { defer wg.Done(); _, errs[i] = ensureEngine(context.Background()) }()
	}
	wg.Wait()
	for _, err := range errs {
		if err != nil {
			t.Fatal(err)
		}
	}
	if l := leftovers(t, cache); len(l) != 0 {
		t.Fatalf("leftovers %v", l)
	}
}

func TestEngineRefusesUnsafeEntries(t *testing.T) {
	for name, bad := range map[string]tarEntry{
		"traversal": {name: "../escape", body: "x", mode: 0o644},
		"absolute":  {name: "/tmp/escape", body: "x", mode: 0o644},
		"symlink":   {name: "bin/link", typ: tar.TypeSymlink},
	} {
		t.Run(name, func(t *testing.T) {
			body := engineArchive(t, append([]tarEntry{bad}, goodEntries...)...)
			_, cache := engineServer(t, body, sum(body))
			if _, err := ensureEngine(context.Background()); err == nil {
				t.Fatal("accepted")
			}
			if l := leftovers(t, cache); len(l) != 0 {
				t.Fatalf("leftovers %v", l)
			}
			if _, err := os.Stat(filepath.Join(cache, "escape")); err == nil {
				t.Fatal("escaped")
			}
		})
	}
}

func TestEmptyPinRefusesDownloadButUsesCachedEngine(t *testing.T) {
	body := engineArchive(t, goodEntries...)
	hits, cache := engineServer(t, body, "")
	if _, err := ensureEngine(context.Background()); err == nil || hits.Load() != 0 {
		t.Fatalf("got %v, hits %d", err, hits.Load())
	}
	host := filepath.Join(cache, "nestlet/engine", engineVersion, "bin/nestlet-host")
	if err := os.MkdirAll(filepath.Dir(host), 0o755); err != nil || os.WriteFile(host, nil, 0o755) != nil {
		t.Fatal("seeding cache")
	}
	if _, err := ensureEngine(context.Background()); err != nil {
		t.Fatal(err)
	}
}
