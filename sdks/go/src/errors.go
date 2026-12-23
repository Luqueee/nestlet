package nestlet

import (
	"context"
	"errors"
	"fmt"
	"regexp"
	"strings"
	"unicode/utf8"

	"github.com/Luqueee/nestlet/sdks/go/src/model"
	"google.golang.org/genproto/googleapis/rpc/errdetails"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/status"
)

// ConfigError reports input that is invalid. It is returned before any request is sent.
type ConfigError struct {
	Field   string
	Problem string
}

func (e *ConfigError) Error() string { return "nestlet: invalid " + e.Field + ": " + e.Problem }

// ErrUnsupportedHost is returned when the host runs without the `system` configuration and does
// not serve machines.
var ErrUnsupportedHost = errors.New("nestlet: host does not serve machines")

// Error is a refusal or failure of the host. The host's own diagnostic is never exposed, except in
// Detail for BuildImage and CommitMachine (Dockerfile line errors, the failing step, bounded
// output, not sanitized and possibly with secrets) and for the kind network-timeout (the guest's
// reason, such as `duplicate address`).
type Error struct {
	Operation string
	// Code is the plain gRPC class of the failure.
	Code codes.Code
	// Kind is what the host's Reason refines the Code to; the Code's class for an unknown Reason.
	Kind ErrorKind
	// Reason is the `reason` of the host's `google.rpc.ErrorInfo` (`volume_in_use`); empty when the
	// host attached none. A refusal before any request has the reason of its Kind.
	Reason string
	// Metadata is the `ErrorInfo` metadata of the host.
	Metadata map[string]string
	// Property names what changed when Kind is KindIncompatibleSnapshot.
	Property string
	Detail   string
}

func (e *Error) Error() string {
	text := fmt.Sprintf("nestlet: %s failed: %s (gRPC %d)", e.Operation, e.Kind, uint32(e.Code))
	image := e.Metadata["image"]
	switch {
	case image == "": // an old host does not name it
	case e.Kind == KindRegistryDenied:
		text += ": " + image + " does not exist or the host has no access to it"
	case e.Kind == KindImageNotFoundInRegistry:
		text += ": " + image + " does not exist"
	}
	return text
}

// ReasonOf is the reason of an error of this package: the host's, or invalid_argument for a
// ConfigError. It is empty for any other error.
func ReasonOf(err error) string {
	var e *Error
	var c *ConfigError
	switch {
	case errors.As(err, &e):
		return e.Reason
	case errors.As(err, &c):
		return "invalid_argument"
	}
	return ""
}

// What a failure without a known reason is: the plain gRPC class, as an old host reports it.
var codeKinds = map[codes.Code]ErrorKind{
	codes.InvalidArgument:    KindInvalidArgument,
	codes.DeadlineExceeded:   KindDeadlineExceeded,
	codes.NotFound:           KindNotFound,
	codes.AlreadyExists:      KindAlreadyExists,
	codes.ResourceExhausted:  KindResourceExhausted,
	codes.FailedPrecondition: KindFailedPrecondition,
	codes.Unavailable:        KindUnavailable,
}

var property = regexp.MustCompile(`^[a-z0-9-]+$`)

const maxDetail = 64 * 1024

// diagnostics is host text for the caller: bounded, control characters other than newline and tab
// replaced.
func diagnostics(text string) string {
	if len(text) > maxDetail {
		text = strings.ToValidUTF8(text[:maxDetail], "\ufffd")
	}
	return strings.Map(func(r rune) rune {
		if r == '\n' || r == '\t' || (r >= 0x20 && r < 0x7f) || r > 0x9f {
			return r
		}
		return utf8.RuneError
	}, text)
}

// refuse is a refusal the SDK makes itself, before any request, in the form of the host's.
func refuse(operation string, code codes.Code, kind ErrorKind) *Error {
	return &Error{Operation: operation, Code: code, Kind: kind, Reason: strings.ReplaceAll(string(kind), "-", "_")}
}

// invalidReply is the error for a host reply that does not have the shape the API promises.
func invalidReply(what string) error { return model.InvalidReply(what) }

type embeddedSetupError struct{ cause error }

func (e *embeddedSetupError) Error() string {
	return "nestlet: cannot start embedded runtime: " + status.Convert(e.cause).Message()
}

func (e *embeddedSetupError) Unwrap() error { return e.cause }

// failure gives a failed call its typed form. It is nil for no error, the caller's own error when
// ctx ended, and the error itself when it did not come from the host.
func failure(ctx context.Context, operation string, err error) error {
	if err == nil {
		return nil
	}
	var setup *embeddedSetupError
	if errors.As(err, &setup) {
		return err
	}
	st, ok := status.FromError(err)
	if !ok {
		return err
	}
	if ctx.Err() != nil && (st.Code() == codes.Canceled || st.Code() == codes.DeadlineExceeded) {
		return ctx.Err()
	}
	if st.Code() == codes.Unimplemented {
		return ErrUnsupportedHost
	}
	kind, known := codeKinds[st.Code()]
	if !known {
		kind = KindInternal
	}
	e := &Error{Operation: operation, Code: st.Code(), Kind: kind}
	for _, d := range st.Details() {
		info, ok := d.(*errdetails.ErrorInfo)
		if !ok {
			continue
		}
		e.Reason, e.Metadata = info.GetReason(), info.GetMetadata()
		if refined, ok := reasonKinds[e.Reason]; ok {
			e.Kind = refined
		}
		break
	}
	if changed := e.Metadata["property"]; e.Kind == KindIncompatibleSnapshot && property.MatchString(changed) {
		e.Property = changed
	}
	if operation == "buildImage" || operation == "commitMachine" || e.Kind == KindNetworkTimeout {
		e.Detail = diagnostics(st.Message())
	}
	return e
}

// replayed runs send once more after a lost connection; the same request id makes the retry a
// replay.
func replayed[T any](ctx context.Context, send func() (T, error)) (T, error) {
	v, err := send()
	var e *Error
	if errors.As(err, &e) && e.Kind == KindUnavailable && ctx.Err() == nil {
		return send()
	}
	return v, err
}
