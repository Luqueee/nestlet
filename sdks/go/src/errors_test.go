package nestlet

import (
	"context"
	"errors"
	"strings"
	"testing"

	"google.golang.org/genproto/googleapis/rpc/errdetails"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/status"
)

func withInfo(t *testing.T, code codes.Code, reason string, metadata map[string]string) error {
	t.Helper()
	st, err := status.New(code, "host text").WithDetails(&errdetails.ErrorInfo{Reason: reason, Metadata: metadata})
	if err != nil {
		t.Fatal(err)
	}
	return st.Err()
}

func TestFailurePreservesLocalSetupDiagnostics(t *testing.T) {
	raw := status.Error(codes.FailedPrecondition, "embedded runtime needs accessible /dev/kvm")
	err := failure(context.Background(), "negotiate", &embeddedSetupError{cause: raw})
	if !strings.Contains(err.Error(), "/dev/kvm") || status.Code(err) != codes.FailedPrecondition {
		t.Fatalf("local setup diagnostic or status lost: %v", err)
	}
}

func TestFailureRefinesCodeByReason(t *testing.T) {
	err := failure(context.Background(), "createVolume", withInfo(t, codes.FailedPrecondition, "volume_in_use", map[string]string{"volume": "v"}))
	var e *Error
	if !errors.As(err, &e) {
		t.Fatalf("not an *Error: %v", err)
	}
	if e.Kind != KindVolumeInUse || e.Reason != "volume_in_use" || e.Code != codes.FailedPrecondition || e.Metadata["volume"] != "v" {
		t.Fatalf("got %+v", e)
	}
	if e.Detail != "" {
		t.Fatalf("host text leaked into Detail: %q", e.Detail)
	}
}

func TestFailureUnknownReasonKeepsTheCodeClass(t *testing.T) {
	var e *Error
	if err := failure(context.Background(), "x", withInfo(t, codes.NotFound, "from_the_future", nil)); !errors.As(err, &e) {
		t.Fatal(err)
	}
	if e.Kind != KindNotFound || e.Reason != "from_the_future" {
		t.Fatalf("got %+v", e)
	}
	if err := failure(context.Background(), "x", status.Error(codes.Aborted, "no details")); !errors.As(err, &e) || e.Kind != KindInternal || e.Reason != "" {
		t.Fatalf("got %+v", e)
	}
}

func TestFailureDetailOnlyWhereDocumented(t *testing.T) {
	raw := status.Error(codes.Aborted, "step 2\x00 failed")
	var e *Error
	if !errors.As(failure(context.Background(), "buildImage", raw), &e) || e.Detail != "step 2\ufffd failed" {
		t.Fatalf("build detail: %+v", e)
	}
	if !errors.As(failure(context.Background(), "stop", raw), &e) || e.Detail != "" {
		t.Fatalf("stop detail: %+v", e)
	}
}

func TestFailureIncompatibleSnapshotProperty(t *testing.T) {
	var e *Error
	good := failure(context.Background(), "restore", withInfo(t, codes.FailedPrecondition, "incompatible_snapshot", map[string]string{"property": "cpu-model"}))
	if !errors.As(good, &e) || e.Property != "cpu-model" {
		t.Fatalf("got %+v", e)
	}
	bad := failure(context.Background(), "restore", withInfo(t, codes.FailedPrecondition, "incompatible_snapshot", map[string]string{"property": "Not Valid!"}))
	if !errors.As(bad, &e) || e.Property != "" {
		t.Fatalf("an unvalidated property was exposed: %+v", e)
	}
}

func TestFailureCallerCancellationAndUnimplemented(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	cancel()
	if err := failure(ctx, "x", status.Error(codes.Canceled, "")); !errors.Is(err, context.Canceled) {
		t.Fatalf("got %v", err)
	}
	// The SDK's own deadline passing while the caller's context is alive is the host's failure.
	var e *Error
	if err := failure(context.Background(), "x", status.Error(codes.DeadlineExceeded, "")); !errors.As(err, &e) || e.Kind != KindDeadlineExceeded {
		t.Fatalf("got %v", err)
	}
	if err := failure(context.Background(), "x", status.Error(codes.Unimplemented, "")); !errors.Is(err, ErrUnsupportedHost) {
		t.Fatalf("got %v", err)
	}
	if failure(context.Background(), "x", nil) != nil {
		t.Fatal("nil must stay nil")
	}
}

func TestReasonOf(t *testing.T) {
	if r := ReasonOf(&ConfigError{Field: "cpus", Problem: "p"}); r != "invalid_argument" {
		t.Fatal(r)
	}
	if r := ReasonOf(refuse("fork", codes.FailedPrecondition, KindFailedPrecondition)); r != "failed_precondition" {
		t.Fatal(r)
	}
	if r := ReasonOf(errors.New("x")); r != "" {
		t.Fatal(r)
	}
}

func TestReplayedRetriesOnceAfterUnavailable(t *testing.T) {
	calls := 0
	_, err := replayed(context.Background(), func() (int, error) {
		calls++
		return 0, &Error{Kind: KindUnavailable}
	})
	if calls != 2 || err == nil {
		t.Fatalf("calls=%d err=%v", calls, err)
	}
	calls = 0
	_, _ = replayed(context.Background(), func() (int, error) {
		calls++
		return 0, &Error{Kind: KindNotFound}
	})
	if calls != 1 {
		t.Fatalf("a refusal was retried: %d", calls)
	}
}

func TestDiagnosticsBounds(t *testing.T) {
	if got := diagnostics(strings.Repeat("a", maxDetail+10)); len(got) != maxDetail {
		t.Fatal(len(got))
	}
}

func TestRefusedPullNamesTheImage(t *testing.T) {
	image := "docker.io/library/app:latest"
	for _, c := range []struct {
		code         codes.Code
		reason, want string
	}{
		{codes.PermissionDenied, "registry_denied", "nestlet: start failed: registry-denied (gRPC 7): " + image + " does not exist or the host has no access to it"},
		{codes.NotFound, "image_not_found_in_registry", "nestlet: start failed: image-not-found-in-registry (gRPC 5): " + image + " does not exist"},
	} {
		err := failure(context.Background(), "start", withInfo(t, c.code, c.reason, map[string]string{"image": image}))
		if err.Error() != c.want {
			t.Errorf("got %q, want %q", err, c.want)
		}
	}
}
