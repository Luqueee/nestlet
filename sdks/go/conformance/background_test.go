package main

import (
	"context"
	"encoding/json"
	"strings"
	"testing"
	"time"

	nestlet "github.com/Luqueee/nestlet/sdks/go/src"
)

// table has a call that ends at once, one that waits for its bound, and one that only passes time.
func table() map[string]operation {
	return map[string]operation{
		"quick": func(context.Context, *nestlet.Client, args, any) (any, error) { return "done", nil },
		"block": func(ctx context.Context, _ *nestlet.Client, _ args, _ any) (any, error) {
			<-ctx.Done()
			return nil, ctx.Err()
		},
		"pause": func(context.Context, *nestlet.Client, args, any) (any, error) {
			time.Sleep(150 * time.Millisecond)
			return "paused", nil
		},
	}
}

func steps(t *testing.T, text string) []step {
	t.Helper()
	var out []step
	if err := decode(text, &out); err != nil {
		t.Fatal(err)
	}
	return out
}

func newScope() *scope { return &scope{vars: map[string]any{}, unique: map[string]string{}} }

func TestAwaitAfterTheBoundOfACallThatEndedInTimePasses(t *testing.T) {
	list := steps(t, `[
		{"call": "quick", "background": {"name": "a", "withinMs": 40}, "expect": {".": "done"}},
		{"call": "pause"},
		{"await": "a"}]`)
	if err := runSteps(context.Background(), nil, table(), list, newScope()); err != nil {
		t.Fatalf("a call that ended in time was reported as an overrun: %v", err)
	}
}

func TestACallStillRunningAtItsBoundFailsTheScenario(t *testing.T) {
	list := steps(t, `[
		{"call": "block", "background": {"name": "a", "withinMs": 40}},
		{"await": "a"}]`)
	err := runSteps(context.Background(), nil, table(), list, newScope())
	if err == nil || !strings.Contains(err.Error(), "did not end within 40 ms") {
		t.Fatalf("got %v, want an overrun of 40 ms", err)
	}
}

func TestACallNeverAwaitedFailsAndIsCancelled(t *testing.T) {
	list := steps(t, `[{"call": "block", "background": {"name": "a", "withinMs": 5000}}]`)
	err := runSteps(context.Background(), nil, table(), list, newScope())
	if err == nil || !strings.Contains(err.Error(), "never awaited") {
		t.Fatalf("got %v, want a never-awaited failure", err)
	}
}

func decode(text string, out *[]step) error {
	d := json.NewDecoder(strings.NewReader(text))
	d.UseNumber()
	return d.Decode(out)
}
