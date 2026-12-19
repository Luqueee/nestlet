package main

import (
	"io"
	"strings"
	"testing"
	"time"
)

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
