package main

import (
	"context"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func validSpec() *prepareSpec {
	return &prepareSpec{source: "a1", target: "a2", agent: "/tmp/agent", guestAgent: "/usr/bin/agent", role: "build", tools: []string{"/usr/bin/runc"}}
}

func TestPrepareSpecValidation(t *testing.T) {
	cases := map[string]struct {
		edit func(*prepareSpec)
		want string
	}{
		"missing source": {func(s *prepareSpec) { s.source = "" }, "--source-disk"},
		"missing role":   {func(s *prepareSpec) { s.role = "" }, "--role"},
		"missing guest":  {func(s *prepareSpec) { s.guestAgent = "" }, "--guest-agent"},
		"same disk":      {func(s *prepareSpec) { s.target = s.source }, "must differ"},
		"relative agent": {func(s *prepareSpec) { s.guestAgent = "bin/agent" }, "absolute"},
		"relative tool":  {func(s *prepareSpec) { s.tools = []string{"runc"} }, "absolute"},
		"multiline tool": {func(s *prepareSpec) { s.tools = []string{"/a\n/b"} }, "single-line"},
	}
	for name, c := range cases {
		s := validSpec()
		c.edit(s)
		if err := s.validate(); err == nil || !strings.Contains(err.Error(), c.want) {
			t.Errorf("%s: got %v, want error containing %q", name, err, c.want)
		}
	}
	if err := validSpec().validate(); err != nil {
		t.Fatal(err)
	}
}

func TestPrepareToolsAreParsedFromFlag(t *testing.T) {
	str := func(v string) *string { return &v }
	f := prepareFlags{source: str("a"), target: str("b"), agent: str("/x"), guestAgent: str("/g"), role: str("system"), tools: str(" /usr/bin/a, ,/usr/bin/b ")}
	spec, err := f.spec()
	if err != nil || len(spec.tools) != 2 || spec.tools[0] != "/usr/bin/a" || spec.tools[1] != "/usr/bin/b" {
		t.Fatalf("got %+v, %v", spec, err)
	}
}

// Errors that happen before any host starts: no lab is needed.
func TestDeriveFailsBeforeTouchingAHost(t *testing.T) {
	for _, name := range labVariables {
		t.Setenv(name, "")
	}
	spec := validSpec()
	spec.agent = filepath.Join(t.TempDir(), "missing")
	if _, err := derive(context.Background(), spec); err == nil || !strings.Contains(err.Error(), "reading the agent") {
		t.Fatalf("missing agent: %v", err)
	}
	spec.agent = filepath.Join(t.TempDir(), "agent")
	if err := os.WriteFile(spec.agent, []byte("x"), 0o755); err != nil {
		t.Fatal(err)
	}
	if _, err := derive(context.Background(), spec); err == nil || !strings.Contains(err.Error(), "real host needs") {
		t.Fatalf("no lab: %v", err)
	}
	spec.target = spec.source
	if _, err := derive(context.Background(), spec); err == nil || !strings.Contains(err.Error(), "must differ") {
		t.Fatalf("same disk: %v", err)
	}
}
