// Command conformance runs the language-neutral scenarios of api/conformance against a fake host
// with the Go SDK and writes the report: per scenario passed, failed or skipped, and the host kind.
//
//	go run ./conformance --host fake [--report FILE] [--only TEXT] [--conformance DIR]
//
// The exit status is nonzero when a scenario failed or the run could not start. Unlike the
// TypeScript runner, which sees the error kind, this one checks the exact `reason` and the
// `metadata` the scenario lists.
package main

import (
	"bytes"
	"context"
	"crypto/rand"
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"os"
	"path/filepath"
	"slices"
	"sort"
	"strings"
	"time"

	nestlet "github.com/Luqueee/nestlet/sdks/go/src"
)

type scenario struct {
	ID       string         `json:"id"`
	Title    string         `json:"title"`
	Verifies map[string]any `json:"verifies"`
	Requires []string       `json:"requires"`
	Host     []string       `json:"host"`
	Fixtures []string       `json:"fixtures"`
	Setup    struct {
		System map[string]any `json:"system"`
	} `json:"setup"`
	Steps []step `json:"steps"`
}

type step struct {
	Await      string `json:"await"`
	Background *struct {
		Name     string  `json:"name"`
		WithinMs float64 `json:"withinMs"`
	} `json:"background"`
	Call    string         `json:"call"`
	On      string         `json:"on"`
	Args    map[string]any `json:"args"`
	Capture string         `json:"capture"`
	Expect  map[string]any `json:"expect"`
	Error   *expectedError `json:"error"`
	Retry   *retry         `json:"retry"`
	Note    string         `json:"note"`
}

// retry repeats a step every 200 ms until it holds or WithinMs (a number or a `$var`) has passed.
type retry struct {
	WithinMs any `json:"withinMs"`
}

type expectedError struct {
	Reason   string         `json:"reason"`
	Metadata map[string]any `json:"metadata"`
	Detail   any            `json:"detail"`
}

type executionMode struct {
	Mode       string `json:"mode"`
	Transport  string `json:"transport"`
	Connection string `json:"connection"`
	Host       string `json:"host"`
}

func executionFor(kind string) executionMode {
	switch kind {
	case "fake", "real":
		return executionMode{"external", "unix-socket", "explicit-socket", kind}
	case "engine":
		return executionMode{"embedded", "in-process", "private-runtime", "embedded"}
	default:
		panic("unknown host kind: " + kind)
	}
}

type outcome struct {
	ID         string         `json:"id"`
	Title      string         `json:"title"`
	Verifies   map[string]any `json:"verifies"`
	Host       string         `json:"host"`
	Execution  executionMode  `json:"execution"`
	Status     string         `json:"status"`
	Cause      string         `json:"cause,omitempty"`
	Reason     string         `json:"reason,omitempty"`
	Notes      []string       `json:"notes"`
	DurationMs int64          `json:"durationMs"`
}

// load reads every scenario file; a field the format does not know is an error.
func load(dir string) ([]scenario, error) {
	files, err := filepath.Glob(filepath.Join(dir, "scenarios", "*.json"))
	if err != nil || len(files) == 0 {
		return nil, fmt.Errorf("no scenarios in %s", dir)
	}
	sort.Strings(files)
	var all []scenario
	for _, file := range files {
		data, err := os.ReadFile(file)
		if err != nil {
			return nil, err
		}
		var doc struct {
			Schema    string     `json:"$schema"`
			Scenarios []scenario `json:"scenarios"`
		}
		dec := json.NewDecoder(bytes.NewReader(data))
		dec.DisallowUnknownFields()
		dec.UseNumber()
		if err := dec.Decode(&doc); err != nil {
			return nil, fmt.Errorf("%s: %w", file, err)
		}
		all = append(all, doc.Scenarios...)
	}
	return all, nil
}

func fail(where, format string, a ...any) error {
	return fmt.Errorf("%s: %s", where, fmt.Sprintf(format, a...))
}

// checkError checks a failed call against the expected `error`: the reason exactly, then each
// metadata key and the detail the scenario lists.
func checkError(want *expectedError, err error, cx *scope, where string) error {
	reason := nestlet.ReasonOf(err)
	if errors.Is(err, nestlet.ErrUnsupportedHost) {
		reason = "unimplemented"
	}
	if reason == "" {
		return fail(where, "failed with a non-SDK error: %v", err)
	}
	if reason != want.Reason {
		return fail(where, "failed with %s (%v), expected %s", reason, err, want.Reason)
	}
	var e *nestlet.Error
	errors.As(err, &e)
	if want.Detail != nil {
		detail := ""
		if e != nil {
			detail = e.Detail
		}
		if why := mismatch(detail, want.Detail, cx); why != "" {
			return fail(where, "detail: %s", why)
		}
	}
	for key, matcher := range want.Metadata {
		seen, ok := any(nil), false
		if e != nil {
			var value string
			if value, ok = e.Metadata[key]; ok {
				seen = value
			}
		}
		if !ok {
			return fail(where, "metadata %s is missing", key)
		}
		if why := mismatch(seen, matcher, cx); why != "" {
			return fail(where, "metadata %s: %s", key, why)
		}
	}
	return nil
}

// call is a step's operation with its arguments and handle resolved, ready to run.
type call struct {
	op operation
	a  map[string]any
	on any
}

// prepare resolves what a step reads from the scenario's variables.
func prepare(table map[string]operation, s step, cx *scope, where string) (call, error) {
	op, ok := table[s.Call]
	if !ok {
		return call{}, fail(where, "the Go runner does not map %s", s.Call)
	}
	var on any
	if s.On != "" {
		if on, ok = cx.vars[s.On]; !ok {
			return call{}, fail(where, "%s was not captured", s.On)
		}
	}
	resolved, err := resolve(normalize(s.Args), cx)
	if err != nil {
		return call{}, fail(where, "%v", err)
	}
	a, _ := resolved.(map[string]any)
	if a == nil {
		a = map[string]any{}
	}
	return call{op, a, on}, nil
}

func runStep(ctx context.Context, c *nestlet.Client, table map[string]operation, s step, cx *scope, where string) error {
	k, err := prepare(table, s, cx, where)
	if err != nil {
		return err
	}
	result, err := k.op(ctx, c, k.a, k.on)
	return judge(s, result, err, cx, where)
}

// metadataOf is the host's ErrorInfo metadata of err (`capability=foreground` for a guest that cannot
// run processes), so an unexpected refusal names what it refused; empty when there is none.
func metadataOf(err error) string {
	var e *nestlet.Error
	if !errors.As(err, &e) || len(e.Metadata) == 0 {
		return ""
	}
	return fmt.Sprintf(" %v", e.Metadata)
}

// judge checks the outcome of a step's call against its `expect` or `error`, and captures it.
func judge(s step, result any, err error, cx *scope, where string) error {
	if err != nil {
		if s.Error == nil {
			return fail(where, "failed with %s: %v%s", cmp(nestlet.ReasonOf(err), "an unknown reason"), err, metadataOf(err))
		}
		return checkError(s.Error, err, cx, where)
	}
	if s.Error != nil {
		return fail(where, "succeeded, expected %s", s.Error.Reason)
	}
	if s.Capture != "" {
		cx.vars[s.Capture] = result
	}
	expect, _ := normalize(s.Expect).(map[string]any)
	if wrong := mismatches(plain(result), expect, cx); len(wrong) > 0 {
		return fail(where, "%s", strings.Join(wrong, "; "))
	}
	return nil
}

// attempt runs a step, repeating it while its `retry` allows; the error is that of the last try.
func attempt(ctx context.Context, c *nestlet.Client, table map[string]operation, s step, cx *scope, where string) error {
	err := runStep(ctx, c, table, s, cx, where)
	if err == nil || s.Retry == nil {
		return err
	}
	within, rerr := resolve(normalize(s.Retry.WithinMs), cx)
	bound, _ := within.(float64)
	if rerr != nil {
		return fail(where, "retry: %v", rerr)
	}
	deadline := time.Now().Add(time.Duration(bound) * time.Millisecond)
	for err != nil && time.Now().Before(deadline) {
		time.Sleep(200 * time.Millisecond)
		err = runStep(ctx, c, table, s, cx, where)
	}
	return err
}

func cmp(a, b string) string {
	if a != "" {
		return a
	}
	return b
}

// normalize turns the json.Number of a decoded value into float64, the one number of a value.
func normalize(v any) any {
	switch n := v.(type) {
	case json.Number:
		f, _ := n.Float64()
		return f
	case []any:
		out := make([]any, len(n))
		for i, item := range n {
			out[i] = normalize(item)
		}
		return out
	case map[string]any:
		out := make(map[string]any, len(n))
		for k, item := range n {
			out[k] = normalize(item)
		}
		return out
	}
	return v
}

// pending is a step started with `background`: its call runs on its own goroutine, bounded by its
// context, and its outcome is judged where the scenario awaits it.
type pending struct {
	step    step
	where   string
	cancel  context.CancelFunc
	done    chan struct{}
	result  any
	err     error
	overran bool // the bound had passed when the call returned
	awaited bool
}

func launch(ctx context.Context, c *nestlet.Client, table map[string]operation, s step, cx *scope, where string) (*pending, error) {
	k, err := prepare(table, s, cx, where)
	if err != nil {
		return nil, err
	}
	bound, cancel := context.WithTimeout(ctx, time.Duration(s.Background.WithinMs)*time.Millisecond)
	p := &pending{step: s, where: where, cancel: cancel, done: make(chan struct{})}
	go func() {
		defer close(p.done)
		p.result, p.err = k.op(bound, c, k.a, k.on)
		// Decided here, when the call ends: an await long after a call that ended in time must not
		// read the expired context as an overrun.
		p.overran = errors.Is(bound.Err(), context.DeadlineExceeded)
		cancel()
	}()
	return p, nil
}

// await waits for the call and judges it; a call its bound cancelled is a failure of the scenario.
func (p *pending) await(cx *scope) error {
	<-p.done
	p.awaited = true
	if p.overran {
		return fail(p.where, "background %s did not end within %.0f ms", p.step.Background.Name, p.step.Background.WithinMs)
	}
	return judge(p.step, p.result, p.err, cx, p.where)
}

// runSteps runs the steps of a scenario. Calls still in background when it ends are cancelled and
// waited for, so none outlives its host; one never awaited fails a scenario that otherwise passed.
func runSteps(ctx context.Context, c *nestlet.Client, table map[string]operation, steps []step, cx *scope) (err error) {
	background := map[string]*pending{}
	var dialed []*nestlet.Client
	defer func() {
		// Every client of the scenario, so none outlives its host; closing twice is harmless.
		for _, one := range dialed {
			_ = one.Close()
		}
		var left []string
		for name, p := range background {
			if !p.awaited {
				left = append(left, name)
				p.cancel()
				<-p.done
			}
		}
		sort.Strings(left)
		switch {
		case len(left) == 0:
		case err != nil:
			err = fmt.Errorf("%w (cancelled in background: %s)", err, strings.Join(left, ", "))
		default:
			err = fmt.Errorf("background %s was never awaited", strings.Join(left, ", "))
		}
	}()
	for i, s := range steps {
		where := fmt.Sprintf("step %d (%s)", i+1, cmp(s.Call, "await "+s.Await))
		switch {
		case s.Await != "":
			p, ok := background[s.Await]
			if !ok {
				return fail(where, "nothing is in background as %s", s.Await)
			}
			if err := p.await(cx); err != nil {
				return err
			}
		case s.Background != nil:
			p, err := launch(ctx, c, table, s, cx, where)
			if err != nil {
				return err
			}
			background[s.Background.Name] = p
		case s.Call == "client.close":
			// A real disconnect of the client's connection, not the abandon of a handle.
			if err := c.Close(); err != nil {
				return fail(where, "closing the client: %v", err)
			}
		case s.Call == "client.connect":
			next, err := cx.dial()
			if err != nil {
				return fail(where, "connecting another client: %v", err)
			}
			dialed = append(dialed, next)
			c = next
		case s.Call == "host.restart":
			next, err := cx.restart(ctx)
			if err != nil {
				return fail(where, "%v", err)
			}
			dialed = append(dialed, next)
			c = next
		default:
			if err := attempt(ctx, c, table, s, cx, where); err != nil {
				return err
			}
		}
	}
	return nil
}

type starter func(ctx context.Context, limits map[string]any) (*runningHost, error)

func embeddedLimitation(sc scenario) (string, error) {
	if !slices.Contains(sc.Host, "real") && !slices.Contains(sc.Host, "engine") {
		return fmt.Sprintf("the scenario runs on %s hosts, not embedded", strings.Join(sc.Host, " and ")), nil
	}
	steps, err := json.Marshal(sc.Steps)
	if err != nil {
		return "", err
	}
	calls := string(steps)
	if strings.Contains(calls, `"call":"host.restart"`) || strings.Contains(calls, `"call":"client.connect"`) {
		return "embedded clients have independent volatile runtimes, not a shared persistent host", nil
	}
	for _, step := range sc.Steps {
		if step.Call == "start" && step.Args["detached"] == true && step.Error == nil {
			return "embedded machines cannot outlive their runtime", nil
		}
	}
	var unsupported []string
	for key := range sc.Setup.System {
		if key != "max_machines" {
			unsupported = append(unsupported, key)
		}
	}
	sort.Strings(unsupported)
	if len(unsupported) > 0 {
		return "embedded runtime cannot apply host configuration: " + strings.Join(unsupported, ", "), nil
	}
	if _, ok := sc.Setup.System["max_machines"]; ok && strings.Contains(calls, `"resource_exhausted"`) {
		return "embedded runtime does not expose the requested max_machines limit", nil
	}
	return "", nil
}

func missingFixture(sc scenario, kind string, fixtures map[string]string) *outcome {
	for _, name := range sc.Fixtures {
		if fixtures[name] == "" {
			reason := fmt.Sprintf("the %s host provides no %s", kind, name)
			if kind == "engine" && (name == "system_disk" || name == "system_disk_image") {
				reason += " (set NESTLET_TEST_SYSTEM_DISK)"
			}
			return &outcome{Status: "skipped", Cause: "fixture", Reason: reason}
		}
	}
	return nil
}

func execute(ctx context.Context, sc scenario, kind, files string, start starter) (o outcome, err error) {
	host, err := start(ctx, sc.Setup.System)
	if err != nil {
		return o, err
	}
	defer func() { err = errors.Join(err, host.stop()) }()
	needsDisk := kind == "engine" && slices.Contains(sc.Fixtures, "system_disk")
	if needsDisk {
		host.fixtures["system_disk"] = host.fixtures["system_disk_image"]
	}
	if absent := missingFixture(sc, kind, host.fixtures); absent != nil {
		return *absent, nil
	}
	if needsDisk {
		var suffix [8]byte
		if _, err := rand.Read(suffix[:]); err != nil {
			return o, fmt.Errorf("generating system disk fixture ID: %w", err)
		}
		disk, err := host.client.ImportSystemDisk(ctx, nestlet.SystemDiskSource{
			Path: host.fixtures["system_disk_image"], ID: fmt.Sprintf("conformance-%x", suffix), Role: "system",
		})
		if err != nil {
			return o, fmt.Errorf("importing system disk fixture: %w", err)
		}
		host.fixtures["system_disk"] = disk.ID
	}
	scratch, err := os.MkdirTemp("", "nc-scratch-")
	if err != nil {
		return o, err
	}
	defer func() { err = errors.Join(err, os.RemoveAll(scratch)) }()
	capabilities, err := host.client.Negotiate(ctx)
	if err != nil {
		return o, err
	}
	for _, name := range sc.Requires {
		have, err := reportsCapability(capabilities, name)
		if err != nil {
			return o, err
		}
		if !have {
			return outcome{Status: "skipped", Cause: "capability", Reason: "the host does not report " + name}, nil
		}
	}
	cx := &scope{
		vars: map[string]any{}, unique: map[string]string{}, scratch: scratch, fixtures: host.fixtures, files: files,
		dial: func() (*nestlet.Client, error) { return nestlet.Dial(host.socket) }, restart: host.restart,
	}
	table := operations(host.socket)
	if err := runSteps(ctx, host.client, table, sc.Steps, cx); err != nil {
		return o, err
	}
	o = outcome{Status: "passed"}
	if max, ok := sc.Setup.System["max_machines"]; kind == "engine" && ok {
		o.Notes = append(o.Notes, fmt.Sprintf("embedded runtime uses its own capacity, not setup.max_machines=%v", max))
	}
	return o, nil
}

func outcomeOf(sc scenario, kind, files string, start starter) outcome {
	began := time.Now()
	var o outcome
	var limitation string
	var classificationErr error
	if kind == "engine" {
		limitation, classificationErr = embeddedLimitation(sc)
	}
	if classificationErr != nil {
		o = outcome{Status: "failed", Reason: classificationErr.Error()}
	} else if limitation != "" {
		o = outcome{Status: "skipped", Cause: "execution mode", Reason: limitation}
	} else if slices.Contains(sc.Fixtures, "fault_host") && (kind != "real" || os.Getenv("NESTLET_FAULT_HOST_BIN") == "") {
		o = outcome{Status: "skipped", Cause: "fixture", Reason: fmt.Sprintf("the %s host provides no fault_host (set NESTLET_FAULT_HOST_BIN)", kind)}
	} else if kind != "engine" && !slices.Contains(sc.Host, kind) {
		o = outcome{Status: "skipped", Cause: "host kind", Reason: fmt.Sprintf("the scenario runs on %s hosts, not %s", strings.Join(sc.Host, " and "), kind)}
	} else {
		ctx, cancel := context.WithTimeout(context.Background(), 2*time.Minute)
		defer cancel()
		var err error
		if o, err = execute(ctx, sc, kind, files, start); err != nil {
			o = outcome{Status: "failed", Reason: err.Error()}
		}
	}
	o.ID, o.Title, o.Verifies, o.Host = sc.ID, sc.Title, sc.Verifies, kind
	o.Execution = executionFor(kind)
	if o.Notes == nil {
		o.Notes = []string{}
	}
	o.DurationMs = time.Since(began).Milliseconds()
	return o
}

func summary(kind string, outcomes []outcome, file string) string {
	counts, causes := map[string]int{}, map[string]int{}
	for _, o := range outcomes {
		counts[o.Status]++
		if o.Status == "skipped" {
			causes[o.Cause]++
		}
	}
	var by []string
	for cause, n := range causes {
		by = append(by, fmt.Sprintf("%d by %s", n, cause))
	}
	sort.Strings(by)
	skipped := ""
	if counts["skipped"] > 0 {
		skipped = " (" + strings.Join(by, ", ") + ")"
	}
	execution := executionFor(kind)
	text := fmt.Sprintf("\nconformance (go) on a %s host (%s, %s, %s, %s): %d passed, %d failed, %d skipped%s",
		kind, execution.Mode, execution.Transport, execution.Connection, execution.Host,
		counts["passed"], counts["failed"], counts["skipped"], skipped)
	var notes []string
	for _, o := range outcomes {
		for _, note := range o.Notes {
			notes = append(notes, "  "+o.ID+" "+note)
		}
	}
	if len(notes) > 0 {
		text += "\nscenario notes:\n" + strings.Join(notes, "\n")
	}
	return text + "\nreport: " + file
}

func hostBinary() (string, error) {
	bin := os.Getenv("NESTLET_HOST_BIN")
	if bin == "" {
		bin, _ = filepath.Abs("../../target/debug/nestletd")
	}
	if _, err := os.Stat(bin); err != nil {
		return "", fmt.Errorf("nestletd not found at %s: build it (cargo build -p nestlet-runtime --bin nestletd) or set NESTLET_HOST_BIN", bin)
	}
	return bin, nil
}

// parseShard reads "I/N" with 1 <= I <= N.
func parseShard(text string) (index, count int, err error) {
	if _, err := fmt.Sscanf(text, "%d/%d", &index, &count); err != nil || index < 1 || index > count {
		return 0, 0, errors.New("--shard I/N needs 1 <= I <= N")
	}
	return index, count, nil
}

func run() (int, error) {
	kind := flag.String("host", "", "host kind: fake, real or engine (the lab of the real tests, NESTLET_* variables; needs QEMU/KVM)")
	reportFile := flag.String("report", "", "where to write the JSON report")
	only := flag.String("only", "", "run the scenarios whose id contains this text")
	id := flag.String("id", "", "run only the scenario with exactly this id")
	shard := flag.String("shard", "1/1", "run every Nth scenario (of those --only selects) starting at the I-th: I/N")
	dir := flag.String("conformance", "../../api/conformance", "the api/conformance directory")
	prepare := flag.Bool("prepare-guest", false, "derive a system or build disk with the current agent instead of running scenarios (--source-disk, --target-disk, --agent, --guest-agent, --role, --tools; real lab)")
	prepareArgs := bindPrepareFlags()
	flag.Parse()
	if *prepare {
		return prepareGuest(prepareArgs)
	}
	var start starter
	switch *kind {
	case "fake":
		bin, err := hostBinary()
		if err != nil {
			return 1, err
		}
		start = func(ctx context.Context, limits map[string]any) (*runningHost, error) {
			return startFake(ctx, bin, limits)
		}
	case "real":
		start = startReal
	case "engine":
		start = startEngine
	default:
		return 1, errors.New("--host fake|real|engine is required")
	}
	scenarios, err := load(*dir)
	if err != nil {
		return 1, err
	}
	index, count, err := parseShard(*shard)
	if err != nil {
		return 1, err
	}
	var outcomes []outcome
	position := 0
	for _, sc := range scenarios {
		if !strings.Contains(sc.ID, *only) || (*id != "" && sc.ID != *id) {
			continue
		}
		position++
		if (position-1)%count != index-1 {
			continue
		}
		o := outcomeOf(sc, *kind, *dir, start)
		outcomes = append(outcomes, o)
		line := fmt.Sprintf("%-7s %s", strings.ToUpper(o.Status), o.ID)
		if o.Reason != "" {
			line += ": " + o.Reason
		}
		fmt.Println(line)
	}
	file := cmp(*reportFile, "conformance-report."+*kind+".json")
	report := map[string]any{"host": *kind, "execution": executionFor(*kind), "sdk": "go", "startedAt": time.Now().UTC().Format(time.RFC3339Nano), "outcomes": outcomes}
	data, _ := json.MarshalIndent(report, "", "  ")
	if err := os.MkdirAll(filepath.Dir(file), 0o755); err != nil {
		return 1, err
	}
	if err := os.WriteFile(file, append(data, '\n'), 0o644); err != nil {
		return 1, err
	}
	fmt.Println(summary(*kind, outcomes, file))
	for _, o := range outcomes {
		if o.Status == "failed" {
			return 1, nil
		}
	}
	return 0, nil
}

func main() {
	code, err := run()
	if err != nil {
		fmt.Fprintln(os.Stderr, err)
	}
	os.Exit(code)
}
