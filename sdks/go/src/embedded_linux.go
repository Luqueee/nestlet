//go:build linux && amd64 && cgo

package nestlet

/*
#cgo LDFLAGS: ${SRCDIR}/embedded/libnestlet_ffi.a -ldl -lpthread -lm -lrt -lutil
#include <stdlib.h>
#include "embedded/nestlet.h"
*/
import "C"

import (
	"archive/tar"
	"compress/gzip"
	"context"
	"crypto/sha256"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"path"
	"strings"
	"sync"
	"unsafe"

	"github.com/Luqueee/nestlet/sdks/go/wire"
	"golang.org/x/sys/unix"
	statuspb "google.golang.org/genproto/googleapis/rpc/status"
	"google.golang.org/grpc"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/metadata"
	"google.golang.org/grpc/status"
	"google.golang.org/protobuf/proto"
)

const (
	embeddedABI         = 2
	embeddedEngineLimit = 2 << 30
)

type embeddedConn struct {
	options  storageOptions
	mu       sync.Mutex
	runtime  *C.nestlet_runtime_v1
	starting *embeddedStartup
	calls    map[*embeddedStream]struct{}
	closing  bool
	closed   chan struct{}
	closeErr error
}

type embeddedStartup struct {
	done chan struct{}
	err  error
}

func newEmbeddedConn(options storageOptions) (*embeddedConn, error) {
	return &embeddedConn{options: options, calls: make(map[*embeddedStream]struct{}), closed: make(chan struct{})}, nil
}

func nativeError(code C.int) error {
	return status.Errorf(codes.Internal, "embedded ABI returned result %d", int(code))
}

func nativeStatus(s C.nestlet_status_v1) error {
	defer C.nestlet_status_free_v1(s)
	message := C.GoBytes(unsafe.Pointer(s.message.data), C.int(s.message.len))
	details := C.GoBytes(unsafe.Pointer(s.details.data), C.int(s.details.len))
	return statusFromEmbedded(int32(s.code), message, details)
}

func statusFromEmbedded(code int32, message, details []byte) error {
	if len(details) != 0 {
		var p statuspb.Status
		if err := proto.Unmarshal(details, &p); err == nil && p.Code == code && p.Message == string(message) {
			return status.FromProto(&p).Err()
		}
	}
	return status.Error(codes.Code(code), string(message))
}

func engineArchive() (*gzip.Reader, *tar.Reader, error) {
	gz, err := gzip.NewReader(strings.NewReader(embeddedEngine))
	if err != nil {
		return nil, nil, err
	}
	return gz, tar.NewReader(gz), nil
}

type engineManifest struct {
	Version  string            `json:"version"`
	Platform string            `json:"platform"`
	Files    map[string]string `json:"files"`
}

// The archive is embedded in the application; engine files only ever exist in memfds.
func openEmbeddedRuntime(options storageOptions) (*C.nestlet_runtime_v1, error) {
	gz, archive, err := engineArchive()
	if err != nil {
		return nil, err
	}
	var manifest []byte
	for {
		header, next := archive.Next()
		if next == io.EOF {
			break
		}
		if next != nil {
			gz.Close()
			return nil, next
		}
		if header.Name == "MANIFEST.json" {
			if manifest != nil || header.Typeflag != tar.TypeReg || header.Size > 8<<20 {
				gz.Close()
				return nil, errors.New("invalid embedded engine manifest")
			}
			manifest, err = io.ReadAll(archive)
			if err != nil {
				gz.Close()
				return nil, err
			}
		}
	}
	if err = gz.Close(); err != nil {
		return nil, err
	}
	if sha256.Sum256(manifest) != embeddedManifestPin {
		return nil, errors.New("embedded engine manifest pin mismatch")
	}
	var index engineManifest
	if err = json.Unmarshal(manifest, &index); err != nil {
		return nil, err
	}
	if index.Version != embeddedVersion || index.Platform != "linux-x86_64" || len(index.Files) == 0 || len(index.Files) > 1024 {
		return nil, errors.New("embedded engine identity mismatch")
	}
	for name := range index.Files {
		if name == "." || strings.HasPrefix(name, "/") || path.Clean(name) != name || strings.HasPrefix(name, "../") {
			return nil, errors.New("invalid embedded engine asset name")
		}
	}
	gz, archive, err = engineArchive()
	if err != nil {
		return nil, err
	}
	defer gz.Close()
	files := make(map[string]*os.File, len(index.Files))
	defer func() {
		for _, file := range files {
			_ = file.Close()
		}
	}()
	var total int64
	for {
		header, next := archive.Next()
		if next == io.EOF {
			break
		}
		if next != nil {
			return nil, next
		}
		if _, ok := index.Files[header.Name]; !ok {
			continue
		}
		if files[header.Name] != nil || header.Typeflag != tar.TypeReg || header.Size < 0 || header.Size > embeddedEngineLimit-total {
			return nil, fmt.Errorf("invalid embedded engine asset %q", header.Name)
		}
		total += header.Size
		fd, err := unix.MemfdCreate("nestlet-engine", unix.MFD_CLOEXEC|unix.MFD_ALLOW_SEALING)
		if err != nil {
			return nil, err
		}
		file := os.NewFile(uintptr(fd), header.Name)
		files[header.Name] = file
		if _, err = io.Copy(file, archive); err != nil {
			return nil, err
		}
	}
	if len(files) != len(index.Files) {
		return nil, errors.New("embedded engine asset is missing")
	}
	assets := C.calloc(C.size_t(len(files)), C.size_t(C.sizeof_nestlet_asset_v1))
	if assets == nil {
		return nil, errors.New("allocating embedded engine assets")
	}
	defer C.free(assets)
	array := unsafe.Slice((*C.nestlet_asset_v1)(assets), len(files))
	var names []unsafe.Pointer
	defer func() {
		for _, name := range names {
			C.free(name)
		}
	}()
	i := 0
	for name, file := range files {
		ptr := C.CString(name)
		if ptr == nil {
			return nil, errors.New("allocating embedded asset name")
		}
		names = append(names, unsafe.Pointer(ptr))
		array[i].name = C.nestlet_bytes_v1{data: (*C.uint8_t)(unsafe.Pointer(ptr)), len: C.size_t(len(name))}
		array[i].fd = C.int(file.Fd())
		i++
	}
	manifestPtr := C.CBytes(manifest)
	defer C.free(manifestPtr)
	versionPtr := C.CString(embeddedVersion)
	defer C.free(unsafe.Pointer(versionPtr))
	dirPtr := C.CString(options.dataDir)
	defer C.free(unsafe.Pointer(dirPtr))
	var runtime *C.nestlet_runtime_v1
	var result C.nestlet_status_v1
	rc := C.nestlet_runtime_open_fds_v1(embeddedABI,
		C.nestlet_bytes_v1{data: (*C.uint8_t)(manifestPtr), len: C.size_t(len(manifest))},
		C.nestlet_bytes_v1{data: (*C.uint8_t)(unsafe.Pointer(versionPtr)), len: C.size_t(len(embeddedVersion))},
		(*C.uint8_t)(unsafe.Pointer(&embeddedManifestPin[0])), (*C.nestlet_asset_v1)(assets), C.size_t(len(files)),
		embeddedEngineLimit,
		C.nestlet_bytes_v1{data: (*C.uint8_t)(unsafe.Pointer(dirPtr)), len: C.size_t(len(options.dataDir))},
		C.uint64_t(options.imageCacheLimit), &runtime, &result)
	if rc != C.NESTLET_OK {
		if result.code != 0 {
			return nil, nativeStatus(result)
		}
		return nil, nativeError(rc)
	}
	return runtime, nil
}

func (c *embeddedConn) ensureRuntime(ctx context.Context) error {
	c.mu.Lock()
	if c.closing {
		c.mu.Unlock()
		return status.Error(codes.Canceled, "embedded runtime is closed")
	}
	if c.runtime != nil {
		c.mu.Unlock()
		return nil
	}
	starting := c.starting
	if starting == nil {
		starting = &embeddedStartup{done: make(chan struct{})}
		c.starting = starting
		go func() {
			runtime, err := openEmbeddedRuntime(c.options)
			if err != nil {
				err = &embeddedSetupError{cause: err}
			}
			c.mu.Lock()
			c.runtime = runtime
			starting.err = err
			c.starting = nil
			close(starting.done)
			c.mu.Unlock()
		}()
	}
	c.mu.Unlock()
	select {
	case <-ctx.Done():
		return status.FromContextError(ctx.Err()).Err()
	case <-starting.done:
		return starting.err
	}
}

func (c *embeddedConn) start(ctx context.Context, method string, mode C.int) (*embeddedStream, error) {
	if err := ctx.Err(); err != nil {
		return nil, status.FromContextError(err).Err()
	}
	const prefix = "/nestlet.machines.v1.MachinesService/"
	if !strings.HasPrefix(method, prefix) || len(method) == len(prefix) || strings.Contains(method[len(prefix):], "/") {
		return nil, status.Error(codes.Unimplemented, "unknown embedded service method")
	}
	if err := c.ensureRuntime(ctx); err != nil {
		return nil, err
	}
	c.mu.Lock()
	defer c.mu.Unlock()
	if c.closing {
		return nil, status.Error(codes.Canceled, "embedded runtime is closed")
	}
	if err := ctx.Err(); err != nil {
		return nil, status.FromContextError(err).Err()
	}
	name := method[len(prefix):]
	ptr := C.CString(name)
	defer C.free(unsafe.Pointer(ptr))
	var call *C.nestlet_call_v1
	rc := C.nestlet_call_start_v1(c.runtime, C.nestlet_bytes_v1{data: (*C.uint8_t)(unsafe.Pointer(ptr)), len: C.size_t(len(name))}, mode, &call)
	if rc != C.NESTLET_OK {
		return nil, nativeError(rc)
	}
	s := &embeddedStream{conn: c, call: call, ctx: ctx, ended: make(chan struct{})}
	c.calls[s] = struct{}{}
	go func() {
		select {
		case <-ctx.Done():
			s.cancel()
			s.release()
		case <-s.ended:
		}
	}()
	return s, nil
}

func (c *embeddedConn) importSystemDisk(ctx context.Context, source SystemDiskSource) (*wire.Disk, error) {
	if err := ctx.Err(); err != nil {
		return nil, status.FromContextError(err).Err()
	}
	fd, err := unix.Open(source.Path, unix.O_RDONLY|unix.O_CLOEXEC|unix.O_NONBLOCK, 0)
	if err != nil {
		return nil, err
	}
	defer unix.Close(fd)
	if err := c.ensureRuntime(ctx); err != nil {
		return nil, err
	}
	c.mu.Lock()
	if c.closing {
		c.mu.Unlock()
		return nil, status.Error(codes.Canceled, "embedded runtime is closed")
	}
	if err := ctx.Err(); err != nil {
		c.mu.Unlock()
		return nil, status.FromContextError(err).Err()
	}
	id, role := C.CString(source.ID), C.CString(source.Role)
	var call *C.nestlet_call_v1
	rc := C.nestlet_call_import_disk_v1(c.runtime, C.int(fd),
		C.nestlet_bytes_v1{data: (*C.uint8_t)(unsafe.Pointer(id)), len: C.size_t(len(source.ID))},
		C.nestlet_bytes_v1{data: (*C.uint8_t)(unsafe.Pointer(role)), len: C.size_t(len(source.Role))}, &call)
	C.free(unsafe.Pointer(id))
	C.free(unsafe.Pointer(role))
	if rc != C.NESTLET_OK {
		c.mu.Unlock()
		return nil, nativeError(rc)
	}
	s := &embeddedStream{conn: c, call: call, ctx: ctx, ended: make(chan struct{})}
	c.calls[s] = struct{}{}
	c.mu.Unlock()
	go func() {
		select {
		case <-ctx.Done():
			s.cancel()
			s.release()
		case <-s.ended:
		}
	}()
	defer s.release()
	reply := new(wire.Disk)
	if err := s.RecvMsg(reply); err != nil {
		if err == io.EOF {
			return nil, status.Error(codes.Internal, "unary call returned no message")
		}
		return nil, err
	}
	var extra []byte
	if err := s.recvTerminal(&extra); err != nil {
		return nil, err
	}
	return reply, nil
}

func (c *embeddedConn) Invoke(ctx context.Context, method string, args, reply any, options ...grpc.CallOption) error {
	headers, trailers, err := embeddedOptions(options)
	if err != nil {
		return err
	}
	for _, header := range headers {
		*header = nil
	}
	for _, trailer := range trailers {
		*trailer = nil
	}
	s, err := c.start(ctx, method, C.NESTLET_UNARY)
	if err != nil {
		return err
	}
	defer s.release()
	defer func() {
		for _, trailer := range trailers {
			*trailer = s.Trailer()
		}
	}()
	if err = s.SendMsg(args); err != nil && err != io.EOF {
		return err
	}
	if err = s.CloseSend(); err != nil && err != io.EOF {
		return err
	}
	if err = s.RecvMsg(reply); err != nil {
		if err == io.EOF {
			return status.Error(codes.Internal, "unary call returned no message")
		}
		return err
	}
	var extra []byte
	return s.recvTerminal(&extra)
}

func (c *embeddedConn) NewStream(ctx context.Context, desc *grpc.StreamDesc, method string, options ...grpc.CallOption) (grpc.ClientStream, error) {
	headers, trailers, err := embeddedOptions(options)
	if err != nil {
		return nil, err
	}
	for _, header := range headers {
		*header = nil
	}
	for _, trailer := range trailers {
		*trailer = nil
	}
	mode := C.int(C.NESTLET_UNARY)
	switch {
	case desc.ClientStreams && desc.ServerStreams:
		mode = C.NESTLET_BIDI_STREAM
	case desc.ClientStreams:
		mode = C.NESTLET_CLIENT_STREAM
	case desc.ServerStreams:
		mode = C.NESTLET_SERVER_STREAM
	}
	s, err := c.start(ctx, method, mode)
	if err != nil {
		return nil, err
	}
	s.trailerTargets = trailers
	return s, nil
}

func embeddedOptions(options []grpc.CallOption) ([]*metadata.MD, []*metadata.MD, error) {
	var headers, trailers []*metadata.MD
	for _, option := range options {
		switch value := option.(type) {
		case grpc.StaticMethodCallOption, grpc.EmptyCallOption:
		case grpc.HeaderCallOption:
			headers = append(headers, value.HeaderAddr)
		case grpc.TrailerCallOption:
			trailers = append(trailers, value.TrailerAddr)
		default:
			return nil, nil, status.Errorf(codes.Unimplemented, "embedded transport does not support call option %T", option)
		}
	}
	return headers, trailers, nil
}

func (c *embeddedConn) Close() error {
	c.mu.Lock()
	if c.closing {
		closed := c.closed
		c.mu.Unlock()
		<-closed
		return c.closeErr
	}
	c.closing = true
	starting := c.starting
	c.mu.Unlock()
	if starting != nil {
		<-starting.done
	}
	c.mu.Lock()
	calls := make([]*embeddedStream, 0, len(c.calls))
	for call := range c.calls {
		calls = append(calls, call)
	}
	runtime := c.runtime
	c.mu.Unlock()
	for _, call := range calls {
		call.cancel()
	}
	for _, call := range calls {
		call.release()
	}
	var err error
	if runtime != nil {
		var result C.nestlet_status_v1
		rc := C.nestlet_runtime_close_v1(runtime, &result)
		if rc != C.NESTLET_OK {
			if result.code != 0 {
				err = nativeStatus(result)
			} else {
				err = nativeError(rc)
			}
		}
		C.nestlet_runtime_free_v1(runtime)
	}
	c.mu.Lock()
	c.closeErr = err
	close(c.closed)
	c.mu.Unlock()
	return err
}

type embeddedStream struct {
	conn           *embeddedConn
	ctx            context.Context
	mu             sync.RWMutex
	sendMu         sync.Mutex
	recvMu         sync.Mutex
	call           *C.nestlet_call_v1
	ended          chan struct{}
	terminal       error
	trailer        metadata.MD
	trailerTargets []*metadata.MD
	complete       bool
	inputClosed    bool
}

func (s *embeddedStream) Header() (metadata.MD, error) { return nil, nil }
func (s *embeddedStream) Trailer() metadata.MD {
	s.mu.RLock()
	defer s.mu.RUnlock()
	return s.trailer.Copy()
}
func (s *embeddedStream) Context() context.Context { return s.ctx }

func (s *embeddedStream) cancel() {
	s.mu.RLock()
	defer s.mu.RUnlock()
	if s.call != nil {
		C.nestlet_call_cancel_v1(s.call)
	}
}

func (s *embeddedStream) release() {
	s.mu.Lock()
	if s.call == nil {
		s.mu.Unlock()
		return
	}
	C.nestlet_call_cancel_v1(s.call)
	C.nestlet_call_free_v1(s.call)
	s.call = nil
	if !s.complete {
		if s.ctx.Err() != nil {
			s.terminal = status.FromContextError(s.ctx.Err()).Err()
		} else {
			s.terminal = status.Error(codes.Canceled, "embedded call closed")
		}
	}
	close(s.ended)
	s.mu.Unlock()
	s.conn.mu.Lock()
	delete(s.conn.calls, s)
	s.conn.mu.Unlock()
}

// Keep the handle alive while polling its borrowed eventfd.
func (s *embeddedStream) pollLocked(fd C.int) error {
	if fd < 0 {
		return status.Error(codes.Internal, "embedded notification unavailable")
	}
	fds := []unix.PollFd{{Fd: int32(fd), Events: unix.POLLIN}}
	for {
		_, err := unix.Poll(fds, -1)
		if errors.Is(err, unix.EINTR) {
			continue
		}
		if err != nil {
			return err
		}
		if fds[0].Revents&(unix.POLLERR|unix.POLLHUP|unix.POLLNVAL) != 0 {
			return status.Error(codes.Internal, "embedded notification failed")
		}
		return nil
	}
}

func (s *embeddedStream) SendMsg(value any) error {
	s.sendMu.Lock()
	defer s.sendMu.Unlock()
	if s.inputClosed {
		return io.EOF
	}
	message, ok := value.(proto.Message)
	if !ok {
		s.release()
		return status.Error(codes.Internal, "request is not protobuf")
	}
	data, err := proto.Marshal(message)
	if err != nil {
		s.release()
		return err
	}
	var ptr *C.uint8_t
	if len(data) != 0 {
		ptr = (*C.uint8_t)(unsafe.Pointer(&data[0]))
	}
	for {
		s.mu.RLock()
		if s.call == nil {
			s.mu.RUnlock()
			return io.EOF
		}
		rc := C.nestlet_call_send_v1(s.call, C.nestlet_bytes_v1{data: ptr, len: C.size_t(len(data))})
		if rc == C.NESTLET_WOULD_BLOCK {
			err = s.pollLocked(C.nestlet_call_write_fd_v1(s.call))
		}
		s.mu.RUnlock()
		if err != nil {
			s.release()
			return err
		}
		if s.ctx.Err() != nil {
			return status.FromContextError(s.ctx.Err()).Err()
		}
		switch rc {
		case C.NESTLET_OK:
			return nil
		case C.NESTLET_WOULD_BLOCK:
			continue
		case C.NESTLET_TERMINAL:
			return io.EOF
		default:
			s.release()
			return nativeError(rc)
		}
	}
}

func (s *embeddedStream) CloseSend() error {
	s.sendMu.Lock()
	defer s.sendMu.Unlock()
	if s.inputClosed {
		return nil
	}
	s.inputClosed = true
	s.mu.RLock()
	if s.call == nil {
		s.mu.RUnlock()
		return nil
	}
	rc := C.nestlet_call_finish_input_v1(s.call)
	s.mu.RUnlock()
	if rc == C.NESTLET_OK || rc == C.NESTLET_TERMINAL {
		return nil
	}
	s.release()
	return nativeError(rc)
}

func (s *embeddedStream) recv() ([]byte, error) {
	for {
		s.mu.RLock()
		if s.call == nil {
			err := s.terminal
			s.mu.RUnlock()
			if err != nil {
				return nil, err
			}
			return nil, io.EOF
		}
		var buffer C.nestlet_buffer_v1
		var result C.nestlet_status_v1
		rc := C.nestlet_call_recv_v1(s.call, &buffer, &result)
		var err error
		if rc == C.NESTLET_WOULD_BLOCK {
			err = s.pollLocked(C.nestlet_call_read_fd_v1(s.call))
		}
		if rc == C.NESTLET_OK {
			data := C.GoBytes(unsafe.Pointer(buffer.data), C.int(buffer.len))
			C.nestlet_buffer_free_v1(buffer)
			s.mu.RUnlock()
			return data, nil
		}
		s.mu.RUnlock()
		if err != nil {
			s.release()
			return nil, err
		}
		if rc == C.NESTLET_TERMINAL {
			details := C.GoBytes(unsafe.Pointer(result.details.data), C.int(result.details.len))
			err = nativeStatus(result)
			if s.ctx.Err() != nil {
				err = status.FromContextError(s.ctx.Err()).Err()
			}
			s.mu.Lock()
			s.terminal = err
			if len(details) != 0 {
				s.trailer = metadata.Pairs("grpc-status-details-bin", string(details))
			}
			for _, target := range s.trailerTargets {
				*target = s.trailer.Copy()
			}
			s.complete = true
			s.mu.Unlock()
			s.release()
			if err == nil {
				return nil, io.EOF
			}
			return nil, err
		}
		if rc != C.NESTLET_WOULD_BLOCK {
			s.release()
			return nil, nativeError(rc)
		}
	}
}

func (s *embeddedStream) RecvMsg(value any) error {
	s.recvMu.Lock()
	defer s.recvMu.Unlock()
	message, ok := value.(proto.Message)
	if !ok {
		s.release()
		return status.Error(codes.Internal, "response is not protobuf")
	}
	data, err := s.recv()
	if err != nil {
		return err
	}
	if err := proto.Unmarshal(data, message); err != nil {
		s.release()
		return status.Errorf(codes.Internal, "invalid embedded response: %v", err)
	}
	return nil
}

func (s *embeddedStream) recvTerminal(extra *[]byte) error {
	s.recvMu.Lock()
	defer s.recvMu.Unlock()
	var err error
	*extra, err = s.recv()
	if err == io.EOF {
		return nil
	}
	if err == nil {
		return status.Error(codes.Internal, "unary call returned multiple messages")
	}
	return err
}
