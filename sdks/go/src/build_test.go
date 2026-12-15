package nestlet

import (
	"context"
	"os"
	"path/filepath"
	"strings"
	"syscall"
	"testing"

	"github.com/Luqueee/nestlet/sdks/go/internal/wire"
)

func collect(t *testing.T, root string) (paths []string, kinds map[string]wire.BuildEntryKind, data map[string]string, err error) {
	t.Helper()
	kinds, data = map[string]wire.BuildEntryKind{}, map[string]string{}
	var last string
	err = contextParts(context.Background(), root, "", func(c *wire.BuildImageRequest) error {
		if e := c.GetEntry(); e != nil {
			paths, last, kinds[e.Path] = append(paths, e.Path), e.Path, e.Kind
		} else {
			data[last] += string(c.GetData())
		}
		return nil
	})
	return
}

func TestContextWalkOrderLinksAndSpecialFiles(t *testing.T) {
	root := t.TempDir()
	write := func(name, body string) {
		p := filepath.Join(root, name)
		if err := os.MkdirAll(filepath.Dir(p), 0o755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(p, []byte(body), 0o644); err != nil {
			t.Fatal(err)
		}
	}
	write("b.txt", "bee")
	write("a/z.txt", "zed")
	write("a/B", "upper")
	if err := os.Symlink("../outside", filepath.Join(root, "a", "link")); err != nil {
		t.Fatal(err)
	}
	if err := syscall.Mkfifo(filepath.Join(root, "pipe"), 0o644); err != nil {
		t.Fatal(err)
	}
	paths, kinds, data, err := collect(t, root)
	if err != nil {
		t.Fatal(err)
	}
	want := "a a/B a/link a/z.txt b.txt" // byte order, a directory before what it holds, no FIFO
	if got := strings.Join(paths, " "); got != want {
		t.Fatalf("got %q, want %q", got, want)
	}
	if kinds["a"] != wire.BuildEntryKind_BUILD_ENTRY_KIND_DIRECTORY || kinds["a/link"] != wire.BuildEntryKind_BUILD_ENTRY_KIND_SYMLINK {
		t.Fatalf("kinds: %v", kinds)
	}
	if data["a/z.txt"] != "zed" || data["b.txt"] != "bee" || data["a/link"] != "" {
		t.Fatalf("data: %v", data)
	}
}

func TestContextWalkRefusesAFileThatChangedWhileSent(t *testing.T) {
	file := filepath.Join(t.TempDir(), "f")
	if err := os.WriteFile(file, []byte("12345"), 0o644); err != nil {
		t.Fatal(err)
	}
	f, size, err := openLocal("context", file)
	if err != nil {
		t.Fatal(err)
	}
	defer f.Close()
	if err := os.Truncate(file, 2); err != nil {
		t.Fatal(err)
	}
	if err := pumpFile("context", f, size, func([]byte) error { return nil }); err == nil || ReasonOf(err) != "invalid_argument" {
		t.Fatalf("got %v", err)
	}
}

func TestPlanChecksStepsBeforeAnythingIsSent(t *testing.T) {
	for name, plan := range map[string]*ImagePlan{
		"base whitespace":  From(ImageName("a b")),
		"run line break":   From(ImageName("alpine")).Run(Shell("a\nb")),
		"relative workdir": From(ImageName("alpine")).Workdir("rel"),
		"escaping copy":    From(ImageName("alpine")).Copy("../x", "/x"),
		"env name":         From(ImageName("alpine")).Env(map[string]string{"A=B": "x"}),
	} {
		if plan.err == nil {
			t.Errorf("%s: accepted", name)
		}
	}
	ok := From(ImageName("alpine")).Run(Argv("echo", "hi")).Env(map[string]string{"K": "v"}).Workdir("/w").Copy("src", "/dst")
	if ok.err != nil || len(ok.steps) != 4 {
		t.Fatalf("%v %d", ok.err, len(ok.steps))
	}
}
