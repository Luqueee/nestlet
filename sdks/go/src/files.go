package nestlet

import (
	"context"
	"time"

	"github.com/Luqueee/nestlet/sdks/go/wire"
	"google.golang.org/grpc/codes"
)

// FileReadOptions are the optional arguments of an operation; the zero value of a member
// selects its default.
type FileReadOptions struct {
	MaxBytes uint64
}

// FileWriteOptions are the optional arguments of an operation; the zero value of a member
// selects its default.
type FileWriteOptions struct {
	Mode uint32
}

// MachineFiles moves files in and out of a running machine.
type MachineFiles struct{ m *Machine }

// Files returns the file operations of the machine.
func (m *Machine) Files() MachineFiles { return MachineFiles{m} }

// Reads the whole file into memory.
func (f MachineFiles) Read(ctx context.Context, path string, options *FileReadOptions) ([]byte, error) {
	m := f.m
	c := m.client
	if options == nil {
		options = &FileReadOptions{}
	}
	_, err := c.gate(ctx, "readFile", func(h *HostCapabilities) bool { return h.Files }, "")
	if err != nil {
		return nil, err
	}
	req := &wire.DownloadMachineFileRequest{MachineId: m.id, Path: path, MaxBytes: options.MaxBytes}
	callCtx, cancel := context.WithTimeout(ctx, 600000*time.Millisecond)
	defer cancel()
	stream, err := c.wire.DownloadMachineFile(callCtx, req)
	if err != nil {
		return nil, failure(ctx, "readFile", err)
	}
	data, err := readAll(stream)
	if err != nil {
		return nil, failure(ctx, "readFile", err)
	}
	return data, nil
}

// Creates the file or atomically replaces it; the parent directory must exist. A string is UTF-8. A link at the final component is refused.
func (f MachineFiles) Write(ctx context.Context, path string, data []byte, options *FileWriteOptions) (*FileWriteResult, error) {
	m := f.m
	c := m.client
	if options == nil {
		options = &FileWriteOptions{}
	}
	capabilities, err := c.gate(ctx, "writeFile", func(h *HostCapabilities) bool { return h.Files }, "")
	if err != nil {
		return nil, err
	}
	if uint64(len(data)) > capabilities.MaxFileBytes {
		return nil, refuse("writeFile", codes.ResourceExhausted, KindFileTooLarge)
	}
	header := &wire.WriteFileHeader{MachineId: m.id, Path: path, Mode: options.Mode}
	callCtx, cancel := context.WithTimeout(ctx, 600000*time.Millisecond)
	defer cancel()
	stream, err := c.wire.UploadMachineFile(callCtx)
	if err != nil {
		return nil, failure(ctx, "writeFile", err)
	}
	reply, err := upload(stream, func(send func(*wire.UploadMachineFileRequest) error) error {
		if err := send(&wire.UploadMachineFileRequest{Part: &wire.UploadMachineFileRequest_Header{Header: header}}); err != nil {
			return err
		}
		return pump(data, func(chunk []byte) error {
			return send(&wire.UploadMachineFileRequest{Part: &wire.UploadMachineFileRequest_Data{Data: chunk}})
		})
	})
	if err != nil {
		return nil, failure(ctx, "writeFile", err)
	}
	return fileWriteResultFromWire(reply)
}

// Streams the local regular file `localPath` (never a link, directory or pipe) to `remotePath` like `write`. A file that changes size while it is sent aborts the upload and leaves nothing. The only operation that reads a caller-selected local path.
func (f MachineFiles) Upload(ctx context.Context, localPath, remotePath string, options *FileWriteOptions) (*FileWriteResult, error) {
	m := f.m
	c := m.client
	if options == nil {
		options = &FileWriteOptions{}
	}
	file, size, err := openLocal("localPath", localPath)
	if err != nil {
		return nil, err
	}
	defer file.Close()
	capabilities, err := c.gate(ctx, "writeFile", func(h *HostCapabilities) bool { return h.Files }, "")
	if err != nil {
		return nil, err
	}
	if size > capabilities.MaxFileBytes {
		return nil, refuse("writeFile", codes.ResourceExhausted, KindFileTooLarge)
	}
	header := &wire.WriteFileHeader{MachineId: m.id, Path: remotePath, Mode: options.Mode}
	callCtx, cancel := context.WithTimeout(ctx, 600000*time.Millisecond)
	defer cancel()
	stream, err := c.wire.UploadMachineFile(callCtx)
	if err != nil {
		return nil, failure(ctx, "writeFile", err)
	}
	reply, err := upload(stream, func(send func(*wire.UploadMachineFileRequest) error) error {
		if err := send(&wire.UploadMachineFileRequest{Part: &wire.UploadMachineFileRequest_Header{Header: header}}); err != nil {
			return err
		}
		return pumpFile("localPath", file, size, func(chunk []byte) error {
			return send(&wire.UploadMachineFileRequest{Part: &wire.UploadMachineFileRequest_Data{Data: chunk}})
		})
	})
	if err != nil {
		return nil, failure(ctx, "writeFile", err)
	}
	return fileWriteResultFromWire(reply)
}
