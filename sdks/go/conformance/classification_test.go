package main

import (
	"context"
	"errors"
	"strings"
	"testing"

	nestlet "github.com/Luqueee/nestlet/sdks/go/src"
)

func TestEmbeddedScenarioClassification(t *testing.T) {
	t.Setenv("NESTLET_OCI_ARCHIVE", "")
	t.Setenv("NESTLET_FAULT_HOST_BIN", "")
	start := func(context.Context, map[string]any) (*runningHost, error) {
		return nil, errors.New("startup marker")
	}
	configured := func(sc scenario, key string, value any) scenario {
		sc.Setup.System = map[string]any{key: value}
		return sc
	}
	base := scenario{Host: []string{"real"}}
	tests := []struct {
		name   string
		kind   string
		sc     scenario
		status string
		cause  string
		reason string
	}{
		{"real scenario is attempted", "engine", base, "failed", "", "startup marker"},
		{"engine scenario is attempted", "engine", scenario{Host: []string{"engine"}}, "failed", "", "startup marker"},
		{"fake scenario excluded", "engine", scenario{Host: []string{"fake"}}, "skipped", "execution mode", "not embedded"},
		{"host restart", "engine", scenario{Host: []string{"real"}, Steps: []step{{Call: "host.restart"}}}, "skipped", "execution mode", "independent volatile runtimes"},
		{"second client", "engine", scenario{Host: []string{"real"}, Steps: []step{{Call: "client.connect"}}}, "skipped", "execution mode", "independent volatile runtimes"},
		{"detached success", "engine", scenario{Host: []string{"real"}, Steps: []step{{Call: "start", Args: map[string]any{"detached": true}}}}, "skipped", "execution mode", "cannot outlive"},
		{"detached rejection", "engine", scenario{Host: []string{"real"}, Steps: []step{{Call: "start", Args: map[string]any{"detached": true}, Error: &expectedError{Reason: "invalid_argument"}}}}, "failed", "", "startup marker"},
		{"nested step", "engine", scenario{Host: []string{"real"}, Steps: []step{{Args: map[string]any{"nested": map[string]any{"call": "client.connect"}}}}}, "skipped", "execution mode", "independent volatile runtimes"},
		{"unsupported configuration", "engine", configured(base, "nat", false), "skipped", "execution mode", "host configuration: nat"},
		{"capacity setup can run", "engine", configured(base, "max_machines", 1), "failed", "", "startup marker"},
		{"capacity assertion", "engine", configured(scenario{Host: []string{"real"}, Steps: []step{{Error: &expectedError{Reason: "resource_exhausted"}}}}, "max_machines", 1), "skipped", "execution mode", "max_machines limit"},
		{"fault fixture", "engine", scenario{Host: []string{"real"}, Fixtures: []string{"fault_host"}}, "skipped", "fixture", "fault_host"},
		{"external real still excludes fake", "real", scenario{Host: []string{"fake"}}, "skipped", "host kind", "not real"},
		{"external fake still excludes real", "fake", base, "skipped", "host kind", "not fake"},
		{"external real still runs real", "real", base, "failed", "", "startup marker"},
	}
	for _, tc := range tests {
		t.Run(tc.name, func(t *testing.T) {
			got := outcomeOf(tc.sc, tc.kind, "", start)
			if got.Status != tc.status || got.Cause != tc.cause || !strings.Contains(got.Reason, tc.reason) {
				t.Fatalf("outcome = %+v, want %s/%s with reason containing %q", got, tc.status, tc.cause, tc.reason)
			}
		})
	}
}

func TestMissingFixturesReportEmbeddedSystemDisk(t *testing.T) {
	sc := scenario{Fixtures: []string{"system_disk"}}
	got := missingFixture(sc, "engine", map[string]string{})
	if got == nil || got.Status != "skipped" || got.Cause != "fixture" || !strings.Contains(got.Reason, "NESTLET_TEST_SYSTEM_DISK") {
		t.Fatalf("missing embedded system disk = %+v", got)
	}
	if got := missingFixture(sc, "real", map[string]string{"system_disk": "base"}); got != nil {
		t.Fatalf("available fixture was skipped: %+v", got)
	}
	got = missingFixture(scenario{Fixtures: []string{"oci_archive"}}, "engine", map[string]string{})
	if got == nil || !strings.Contains(got.Reason, "oci_archive") {
		t.Fatalf("missing OCI fixture = %+v", got)
	}
	got = missingFixture(scenario{Fixtures: []string{"system_disk_image"}}, "engine", map[string]string{})
	if got == nil || !strings.Contains(got.Reason, "NESTLET_TEST_SYSTEM_DISK") {
		t.Fatalf("missing system disk image = %+v", got)
	}
}

func TestDiskImportOperationRejectsExternalHost(t *testing.T) {
	client, err := nestlet.Dial("/nonexistent/nestlet.sock")
	if err != nil {
		t.Fatal(err)
	}
	defer client.Close()
	_, err = operations("")["disks.import"](context.Background(), client, args{
		"path": "/nonexistent/source", "id": "base", "role": "system",
	}, nil)
	if !errors.Is(err, nestlet.ErrUnsupportedHost) {
		t.Fatalf("external import: %v", err)
	}
}
