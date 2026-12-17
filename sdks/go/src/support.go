package nestlet

import (
	"crypto/rand"
	"errors"
	"fmt"
	"io"
	"math"
	"os"
	"regexp"
	"strings"
	"sync"
	"syscall"
	"time"

	"google.golang.org/grpc"
)

// chunkBytes is the size of the data parts of a stream.
const chunkBytes = 1 << 20

const mebibyte = 1 << 20

var patterns sync.Map

// matches reports whether the whole of s matches pattern.
func matches(pattern, s string) bool {
	re, ok := patterns.Load(pattern)
	if !ok {
		re, _ = patterns.LoadOrStore(pattern, regexp.MustCompile("^(?:"+pattern+")$"))
	}
	return re.(*regexp.Regexp).MatchString(s)
}

// checkText refuses an empty value or one that does not match the pattern ("" for none).
func checkText(field, value, pattern, reason string) error {
	if value == "" || (pattern != "" && !matches(pattern, value)) {
		if reason == "" {
			reason = "must be a non-empty string"
		}
		return &ConfigError{Field: field, Problem: reason}
	}
	return nil
}

// checkReference refuses the name of a handle the host owns that is empty or malformed.
func checkReference(field, what, name, pattern string) error {
	if name == "" || (pattern != "" && !matches(pattern, name)) {
		return &ConfigError{Field: field, Problem: "must be a " + what + " or its name"}
	}
	return nil
}

// imageParts is the host of an image handle (empty for a tag or digest) and the reference to send.
func imageParts(field string, image ImageRef) (hostID, reference string, err error) {
	if image != nil {
		hostID, reference = imageTarget(image)
	}
	if reference == "" {
		return "", "", &ConfigError{Field: field, Problem: "must be an Image or a tag or digest string"}
	}
	return hostID, reference, nil
}

// MachineRef names a machine: a *Machine of this client, which must be running where the
// operation needs it, or a MachineID, the ID or name the host knows it by.
type MachineRef interface {
	machineTarget() string
}

// MachineID is a machine referred to by its ID or name.
type MachineID string

func (n MachineID) machineTarget() string { return string(n) }

// machineTarget is the ID of a machine reference.
func machineTarget(field string, machine MachineRef) (string, error) {
	var id string
	if machine != nil {
		id = machine.machineTarget()
	}
	if id == "" {
		return "", &ConfigError{Field: field, Problem: "must be a Machine or a machine ID or name"}
	}
	return id, nil
}

// Command is what a machine runs: a shell command line or the literal arguments of one program.
type Command struct {
	shell   string
	argv    []string
	isShell bool
}

// Shell runs the line with the guest's shell.
func Shell(line string) Command { return Command{shell: line, isShell: true} }

// Argv runs one program with literal arguments, no shell.
func Argv(argv ...string) Command { return Command{argv: argv} }

func (c Command) parts(field string) (argv []string, shell string, err error) {
	if c.isShell {
		if c.shell == "" {
			return nil, "", &ConfigError{Field: field, Problem: "shell command must not be empty"}
		}
		return nil, c.shell, nil
	}
	if len(c.argv) == 0 {
		return nil, "", &ConfigError{Field: field, Problem: "argv must be a non-empty array of strings"}
	}
	return append([]string(nil), c.argv...), "", nil
}

// mebibytes is a size in bytes rounded up to whole MiB.
func mebibytes(field string, size uint64) (uint32, error) {
	mib := size / mebibyte
	if size%mebibyte != 0 {
		mib++
	}
	if mib > math.MaxUint32 {
		return 0, &ConfigError{Field: field, Problem: "is too large"}
	}
	return uint32(mib), nil
}

// registryOf is the registry a reference names: docker's rule, a first component with `.` or
// `:` or `localhost`.
func registryOf(reference string) string {
	first, _, found := strings.Cut(reference, "/")
	if found && (strings.ContainsAny(first, ".:") || first == "localhost") {
		return first
	}
	return "docker.io"
}

// deadlineOf is how long the SDK waits for the host: `base`, or the request's own timeout plus
// `grace` when that is longer (or, with fieldOrBase, whenever it is set).
func deadlineOf(base uint64, field uint32, grace uint64, fieldOrBase bool) time.Duration {
	if fieldOrBase {
		ms := base
		if field != 0 {
			ms = uint64(field)
		}
		return time.Duration(ms+grace) * time.Millisecond
	}
	return time.Duration(max(base, uint64(field)+grace)) * time.Millisecond
}

// newRequestID is a fresh identity for a call the host may see twice.
func newRequestID() string {
	var b [16]byte
	_, _ = rand.Read(b[:])
	b[6] = b[6]&0x0f | 0x40
	b[8] = b[8]&0x3f | 0x80
	return fmt.Sprintf("%x-%x-%x-%x-%x", b[0:4], b[4:6], b[6:8], b[8:10], b[10:])
}

// normalized reports whether an absolute path has no empty, "." or ".." part.
func normalized(path string) bool {
	for _, part := range strings.Split(path[1:], "/") {
		if part == "" || part == "." || part == ".." {
			return false
		}
	}
	return true
}

// openLocal opens the local file as it is: never a link, and regular.
func openLocal(field, path string) (*os.File, uint64, error) {
	if path == "" || strings.ContainsRune(path, 0) {
		return nil, 0, &ConfigError{Field: field, Problem: "must be a non-empty path without NUL"}
	}
	bad := &ConfigError{Field: field, Problem: "must be an existing regular file, not a link"}
	// O_NONBLOCK keeps a FIFO from blocking the open; the stat below refuses it.
	file, err := os.OpenFile(path, os.O_RDONLY|syscall.O_NOFOLLOW|syscall.O_NONBLOCK, 0)
	if err != nil {
		return nil, 0, bad
	}
	info, err := file.Stat()
	if err != nil || !info.Mode().IsRegular() {
		_ = file.Close()
		return nil, 0, bad
	}
	return file, uint64(info.Size()), nil
}

// openRegular opens a regular file; a link to one is fine.
func openRegular(field, path string) (*os.File, uint64, error) {
	bad := &ConfigError{Field: field, Problem: "must be an existing regular file"}
	if path == "" || strings.ContainsRune(path, 0) {
		return nil, 0, bad
	}
	file, err := os.Open(path)
	if err != nil {
		return nil, 0, bad
	}
	info, err := file.Stat()
	if err != nil || !info.Mode().IsRegular() {
		_ = file.Close()
		return nil, 0, bad
	}
	return file, uint64(info.Size()), nil
}

// pump sends data in parts.
func pump(data []byte, send func([]byte) error) error {
	for len(data) > 0 {
		n := min(len(data), chunkBytes)
		if err := send(data[:n]); err != nil {
			return err
		}
		data = data[n:]
	}
	return nil
}

// pumpFile sends exactly size bytes of the file; a file that changed meanwhile fails the call.
func pumpFile(field string, file *os.File, size uint64, send func([]byte) error) error {
	changed := &ConfigError{Field: field, Problem: "changed size while uploading"}
	var sent uint64
	for {
		// One byte more than the file holds, so growth shows as an excess read.
		buf := make([]byte, min(chunkBytes, size-sent+1))
		n, err := file.Read(buf)
		sent += uint64(n)
		if sent > size {
			return changed
		}
		if n > 0 {
			if sendErr := send(buf[:n]); sendErr != nil {
				return sendErr
			}
		}
		if errors.Is(err, io.EOF) {
			break
		}
		if err != nil {
			return err
		}
	}
	if sent != size {
		return changed
	}
	return nil
}

// pumpReader sends everything the reader holds.
func pumpReader(r io.Reader, send func([]byte) error) error {
	for {
		buf := make([]byte, chunkBytes)
		n, err := r.Read(buf)
		if n > 0 {
			if sendErr := send(buf[:n]); sendErr != nil {
				return sendErr
			}
		}
		if errors.Is(err, io.EOF) {
			return nil
		}
		if err != nil {
			return err
		}
	}
}

// readAll joins the data parts of a stream.
func readAll[T any, P interface {
	*T
	GetData() []byte
}](stream grpc.ServerStreamingClient[T]) ([]byte, error) {
	var out []byte
	for {
		chunk, err := stream.Recv()
		if errors.Is(err, io.EOF) {
			return out, nil
		}
		if err != nil {
			return nil, err
		}
		out = append(out, P(chunk).GetData()...)
	}
}

// upload runs send over the stream, then closes it and returns the reply. A failure of send that
// is not the end of the stream is the caller's own (a file that changed): the caller's deferred
// cancel ends the call.
func upload[Req, Res any](stream grpc.ClientStreamingClient[Req, Res], send func(func(*Req) error) error) (*Res, error) {
	if err := send(stream.Send); err != nil && !errors.Is(err, io.EOF) {
		return nil, err
	}
	return stream.CloseAndRecv()
}

// writeNew writes the parts `fill` produces to a private temporary file beside path, then links
// it into place: an existing path is never replaced, and a failure leaves no file.
func writeNew(path string, fill func(write func([]byte) error) error) error {
	partial := path + ".partial-" + newRequestID()
	file, err := os.OpenFile(partial, os.O_WRONLY|os.O_CREATE|os.O_EXCL, 0o600)
	if err != nil {
		return err
	}
	defer func() { _ = os.Remove(partial) }()
	err = fill(func(part []byte) error {
		_, err := file.Write(part)
		return err
	})
	if err == nil {
		err = file.Sync()
	}
	if closeErr := file.Close(); err == nil {
		err = closeErr
	}
	if err != nil {
		return err
	}
	if err := os.Link(partial, path); err != nil {
		if errors.Is(err, os.ErrExist) {
			return &ConfigError{Field: "path", Problem: "already exists"}
		}
		return err
	}
	return nil
}
