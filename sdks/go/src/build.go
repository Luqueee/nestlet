package nestlet

import (
	"context"
	"io/fs"
	"os"
	"path/filepath"
	"slices"
	"strings"

	"github.com/Luqueee/nestlet/sdks/go/internal/wire"
)

// BuildOptions are the optional arguments of a build.
type BuildOptions struct {
	// Context is a local directory the build may copy from; the host applies the ignore rules.
	Context string
	// Ignore lists patterns added to the `.dockerignore` of the context.
	Ignore []string
	// Network names a build network of Negotiate().BuildNetworks; none by default.
	Network string
	// NoCache rebuilds every step.
	NoCache   bool
	TimeoutMs uint32
}

// BuildImage builds the Dockerfile text in an isolated build VM of the host and tags the result.
func (c *Client) BuildImage(ctx context.Context, tag, dockerfile string, options *BuildOptions) (*BuiltImage, error) {
	if dockerfile == "" {
		return nil, &ConfigError{Field: "dockerfile", Problem: "must be a non-empty string"}
	}
	return c.submit(ctx, tag, options, func(h *wire.BuildHeader) {
		h.Source = &wire.BuildHeader_Dockerfile{Dockerfile: dockerfile}
	})
}

// BuildPlan builds the plan the host renders to a Dockerfile; a plan that copies needs
// options.Context.
func (c *Client) BuildPlan(ctx context.Context, tag string, plan *ImagePlan, options *BuildOptions) (*BuiltImage, error) {
	if plan.err != nil {
		return nil, plan.err
	}
	if options == nil {
		options = &BuildOptions{}
	}
	hasCopy := slices.ContainsFunc(plan.steps, func(s *wire.BuildStep) bool { return s.GetCopy() != nil })
	if hasCopy && options.Context == "" {
		return nil, &ConfigError{Field: "context", Problem: "is required when the plan copies files"}
	}
	return c.submit(ctx, tag, options, func(h *wire.BuildHeader) {
		h.Source = &wire.BuildHeader_Plan{Plan: &wire.BuildPlan{Base: plan.base, Steps: plan.steps}}
	})
}

// ImagePlan is an image described by a base and the steps on it. Nothing is checked against the
// host, read or sent until BuildPlan; the first invalid step is reported there.
type ImagePlan struct {
	base  string
	steps []*wire.BuildStep
	err   error
}

// From starts a plan on a base image: an *Image of the host, or a tag or digest.
func From(base ImageRef) *ImagePlan {
	p := &ImagePlan{}
	_, reference, err := imageParts("base", base)
	switch {
	case err != nil:
		p.err = &ConfigError{Field: "base", Problem: "must be an Image or a non-empty string"}
	case strings.ContainsAny(reference, " \t\r\n\x00"):
		p.err = &ConfigError{Field: "base", Problem: "must not contain whitespace"}
	default:
		p.base = reference
	}
	return p
}

func (p *ImagePlan) add(step *wire.BuildStep, err error) *ImagePlan {
	switch {
	case p.err != nil:
	case err != nil:
		p.err = err
	default:
		p.steps = append(p.steps, step)
	}
	return p
}

// A newline would end the instruction and start another one.
func lineBreak(s string) bool { return strings.ContainsAny(s, "\x00\n\r") }

// Run adds a command run in the image.
func (p *ImagePlan) Run(command Command) *ImagePlan {
	argv, shell, err := command.parts("run")
	switch {
	case err != nil, command.isShell && (strings.TrimSpace(shell) == "" || lineBreak(shell)),
		!command.isShell && argv[0] == "":
		return p.add(nil, &ConfigError{Field: "run", Problem: "must be a non-empty command string without line breaks, or a non-empty array of strings"})
	case command.isShell:
		return p.add(&wire.BuildStep{Step: &wire.BuildStep_Run{Run: &wire.BuildRun{Form: &wire.BuildRun_Shell{Shell: shell}}}}, nil)
	}
	return p.add(&wire.BuildStep{Step: &wire.BuildStep_Run{Run: &wire.BuildRun{Form: &wire.BuildRun_Exec{Exec: &wire.BuildExec{Argv: argv}}}}}, nil)
}

// Env sets environment variables, in key order.
func (p *ImagePlan) Env(vars map[string]string) *ImagePlan {
	keys := make([]string, 0, len(vars))
	for key := range vars {
		keys = append(keys, key)
	}
	slices.Sort(keys)
	set := make([]*wire.BuildVar, 0, len(keys))
	for _, key := range keys {
		switch {
		case key == "" || strings.ContainsAny(key, "=\t\n\v\f\r \x00"):
			return p.add(nil, &ConfigError{Field: "env", Problem: `names must be non-empty without "=", whitespace or NUL`})
		case lineBreak(vars[key]):
			return p.add(nil, &ConfigError{Field: "env", Problem: "the value of " + key + " must be a string without line breaks"})
		}
		set = append(set, &wire.BuildVar{Name: key, Value: vars[key]})
	}
	return p.add(&wire.BuildStep{Step: &wire.BuildStep_Env{Env: &wire.BuildVars{Vars: set}}}, nil)
}

// Workdir sets the working directory.
func (p *ImagePlan) Workdir(path string) *ImagePlan {
	if !strings.HasPrefix(path, "/") || lineBreak(path) {
		return p.add(nil, &ConfigError{Field: "workdir", Problem: "must be an absolute path without line breaks"})
	}
	return p.add(&wire.BuildStep{Step: &wire.BuildStep_Workdir{Workdir: path}}, nil)
}

// Copy copies source, a path relative to the build context, to destination in the image.
func (p *ImagePlan) Copy(source, destination string) *ImagePlan {
	switch {
	case source == "" || strings.HasPrefix(source, "/") || strings.ContainsRune(source, 0):
		return p.add(nil, &ConfigError{Field: "copy", Problem: "source must be a non-empty path relative to the context"})
	case slices.Contains(strings.Split(source, "/"), ".."):
		return p.add(nil, &ConfigError{Field: "copy", Problem: `source must not contain ".." segments`})
	case destination == "" || strings.ContainsRune(destination, 0):
		return p.add(nil, &ConfigError{Field: "copy", Problem: "destination must be a non-empty path"})
	}
	return p.add(&wire.BuildStep{Step: &wire.BuildStep_Copy{Copy: &wire.BuildCopy{Source: source, Destination: destination}}}, nil)
}

// submit sends the source and the files of the context; the host renders, filters, checks and
// builds.
func (c *Client) submit(ctx context.Context, tag string, options *BuildOptions, source func(*wire.BuildHeader)) (*BuiltImage, error) {
	if tag == "" {
		return nil, &ConfigError{Field: "tag", Problem: "must be a non-empty string"}
	}
	if options == nil {
		options = &BuildOptions{}
	}
	capabilities, err := c.gate(ctx, "buildImage", func(h *HostCapabilities) bool { return h.Build }, KindUnsupportedCapability)
	if err != nil {
		return nil, err
	}
	if options.Network != "" && !slices.Contains(capabilities.BuildNetworks, options.Network) {
		return nil, &ConfigError{Field: "network", Problem: "must be one of Negotiate().BuildNetworks"}
	}
	ignore := slices.Clone(options.Ignore)
	if dir := options.Context; dir != "" {
		if info, err := os.Stat(dir); err != nil || !info.IsDir() || strings.ContainsRune(dir, 0) {
			return nil, &ConfigError{Field: "context", Problem: "must be an existing directory"}
		}
		ignore = append(dockerignore(dir), ignore...)
	}
	header := &wire.BuildHeader{
		Tag: tag, Network: options.Network, NoCache: options.NoCache, TimeoutMs: options.TimeoutMs, Ignore: ignore,
	}
	source(header)
	return c.uploadBuild(ctx, header, func(send func(*wire.BuildImageRequest) error) error {
		if options.Context == "" {
			return nil
		}
		return contextParts(ctx, options.Context, "", send)
	})
}

// dockerignore is the lines of the context's own `.dockerignore`, which the host reads.
func dockerignore(dir string) []string {
	path := filepath.Join(dir, ".dockerignore")
	if info, err := os.Lstat(path); err != nil || !info.Mode().IsRegular() {
		return nil
	}
	text, err := os.ReadFile(path)
	if err != nil {
		return nil
	}
	return strings.Split(strings.ReplaceAll(string(text), "\r\n", "\n"), "\n")
}

// unixMode is the permission bits of a file with setuid, setgid and sticky, as the host sees them.
func unixMode(m fs.FileMode) uint32 {
	mode := uint32(m.Perm())
	for flag, bit := range map[fs.FileMode]uint32{fs.ModeSetuid: 0o4000, fs.ModeSetgid: 0o2000, fs.ModeSticky: 0o1000} {
		if m&flag != 0 {
			mode |= bit
		}
	}
	return mode
}

// contextParts sends every directory, file and link below root/base, in byte order with a
// directory before what it holds. Links are never followed; sockets, pipes and devices are skipped.
func contextParts(ctx context.Context, root, base string, send func(*wire.BuildImageRequest) error) error {
	entries, err := os.ReadDir(filepath.Join(root, base))
	if err != nil {
		return &ConfigError{Field: "context", Problem: "cannot read " + base}
	}
	entry := func(e *wire.BuildEntry) error {
		return send(&wire.BuildImageRequest{Part: &wire.BuildImageRequest_Entry{Entry: e}})
	}
	for _, e := range entries {
		if err := ctx.Err(); err != nil {
			return err
		}
		path := e.Name()
		if base != "" {
			path = base + "/" + path
		}
		full := filepath.Join(root, path)
		info, err := os.Lstat(full)
		if err != nil {
			return &ConfigError{Field: "context", Problem: "cannot read " + path}
		}
		switch {
		case info.IsDir():
			err = entry(&wire.BuildEntry{Path: path, Kind: wire.BuildEntryKind_BUILD_ENTRY_KIND_DIRECTORY, Mode: unixMode(info.Mode())})
			if err == nil {
				err = contextParts(ctx, root, path, send)
			}
		case info.Mode()&fs.ModeSymlink != 0:
			target, linkErr := os.Readlink(full)
			if linkErr != nil {
				return &ConfigError{Field: "context", Problem: "cannot read " + path}
			}
			err = entry(&wire.BuildEntry{Path: path, Kind: wire.BuildEntryKind_BUILD_ENTRY_KIND_SYMLINK, Mode: 0o777, LinkTarget: target})
		case info.Mode().IsRegular():
			err = contextFile(path, full, send)
		}
		if err != nil {
			return err
		}
	}
	return nil
}

func contextFile(path, full string, send func(*wire.BuildImageRequest) error) error {
	file, _, err := openLocal("context", full)
	if err != nil {
		return &ConfigError{Field: "context", Problem: "cannot read " + path}
	}
	defer file.Close()
	info, err := file.Stat()
	if err != nil {
		return &ConfigError{Field: "context", Problem: "cannot read " + path}
	}
	size := uint64(info.Size())
	entry := &wire.BuildEntry{Path: path, Kind: wire.BuildEntryKind_BUILD_ENTRY_KIND_FILE, Mode: unixMode(info.Mode()), Size: size}
	if err := send(&wire.BuildImageRequest{Part: &wire.BuildImageRequest_Entry{Entry: entry}}); err != nil {
		return err
	}
	return pumpFile("context", file, size, func(data []byte) error {
		return send(&wire.BuildImageRequest{Part: &wire.BuildImageRequest_Data{Data: data}})
	})
}
