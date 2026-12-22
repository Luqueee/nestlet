package main

import (
	"io"
	"strings"
	"testing"
	"time"
)

func TestExecutionReportsConfiguredExternalPath(t *testing.T) {
	for _, tc := range []struct {
		kind       string
		connection string
		host       string
	}{
		{"fake", "explicit-socket", "fake"},
		{"real", "explicit-socket", "real"},
	} {
		t.Run(tc.kind, func(t *testing.T) {
			want := executionMode{"external", "unix-socket", tc.connection, tc.host}
			if got := executionFor(tc.kind); got != want {
				t.Fatalf("executionFor(%q) = %+v, want %+v", tc.kind, got, want)
			}
			if got := summary(tc.kind, nil, "report.json"); !strings.Contains(got, tc.connection+", "+tc.host) {
				t.Fatalf("summary does not identify execution: %s", got)
			}
			skipped := outcomeOf(scenario{ID: "test"}, tc.kind, "", nil)
			if skipped.Status != "skipped" || skipped.Reason == "" || skipped.Execution != want {
				t.Fatalf("skipped scenario lost its execution or reason: %+v", skipped)
			}
		})
	}
	t.Run("engine", func(t *testing.T) {
		want := executionMode{"embedded", "in-process", "private-runtime", "embedded"}
		if got := executionFor("engine"); got != want {
			t.Fatalf("executionFor(engine) = %+v, want %+v", got, want)
		}
		if got := summary("engine", nil, "report.json"); !strings.Contains(got, "private-runtime, embedded") {
			t.Fatalf("summary does not identify embedded execution: %s", got)
		}
	})
}

func TestWaitForSeesOutputThatArrivesLater(t *testing.T) {
	r, w := io.Pipe()
	c := newOutput()
	go c.readFrom(r)
	go func() {
		time.Sleep(50 * time.Millisecond)
		w.Write([]byte("ready\npty-size 24 "))
		time.Sleep(50 * time.Millisecond)
		w.Write([]byte("80"))
		w.Close()
	}()
	if err := c.waitFor("pty-size 24 80", 5*time.Second); err != nil {
		t.Fatal(err)
	}
	if got := string(c.bytes()); got != "ready\npty-size 24 80" {
		t.Fatalf("output %q", got)
	}
}

func TestWaitForFailsNamingTheTextAndTheOutputSoFar(t *testing.T) {
	r, w := io.Pipe()
	c := newOutput()
	go c.readFrom(r)
	w.Write([]byte("hello"))
	err := c.waitFor("never", 100*time.Millisecond)
	if err == nil || !strings.Contains(err.Error(), `"never"`) || !strings.Contains(err.Error(), `"hello"`) {
		t.Fatalf("timeout error: %v", err)
	}
	w.Close()
	if err := c.waitFor("never", 5*time.Second); err == nil || !strings.Contains(err.Error(), "ended") {
		t.Fatalf("end of output must fail at once: %v", err)
	}
}
