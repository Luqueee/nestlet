package main

import (
	"bytes"
	"context"
	"crypto/rand"
	"encoding/hex"
	"fmt"
	"math"
	"os"
	"path/filepath"
	"reflect"
	"regexp"
	"strconv"
	"strings"
	"time"

	nestlet "github.com/Luqueee/nestlet/sdks/go/src"
)

// Values are nil, bool, float64, string, []byte, []any and map[string]any: the JSON of a scenario
// plus bytes. Captured results stay Go values until a path or an expectation reads them.

// scope is what the steps of a scenario share.
type scope struct {
	vars     map[string]any
	unique   map[string]string
	scratch  string
	fixtures map[string]string
	files    string
	// dial opens another client of the scenario's host, which runSteps closes with the others.
	dial func() (*nestlet.Client, error)
	// restart is host.restart: it returns the first client of the new host, closed with the others.
	restart func(ctx context.Context) (*nestlet.Client, error)
}

const maxSafe = 1 << 53

// plain is a result as the JSON the scenarios describe: no handles, no times, no named types.
func plain(v any) any {
	switch m := v.(type) {
	case *nestlet.Machine:
		out := observation(m)
		if f := m.Forward(); f != nil {
			out["forward"] = plain(f)
		}
		if r := m.Restored(); r != nil {
			out["restored"] = plain(r)
		}
		return out
	case *nestlet.MachineObserver:
		return observation(m)
	}
	return plainValue(reflect.ValueOf(v))
}

// observation is what a machine handle and an observer both say about the machine.
func observation(m interface {
	ID() string
	Name() string
	State() nestlet.MachineState
	Mounts() []nestlet.MachineMount
	IP() string
	ImageDigest() string
	Network() *nestlet.MachineNetwork
},
) map[string]any {
	out := map[string]any{"id": m.ID(), "state": string(m.State()), "mounts": plain(orEmpty(m.Mounts()))}
	for key, value := range map[string]any{"name": m.Name(), "ip": m.IP(), "imageDigest": m.ImageDigest()} {
		if value != "" {
			out[key] = value
		}
	}
	if n := m.Network(); n != nil {
		out["network"] = plain(n)
	}
	return out
}

func orEmpty[T any](s []T) []T {
	if s == nil {
		return []T{}
	}
	return s
}

func plainValue(v reflect.Value) any {
	if !v.IsValid() {
		return nil
	}
	switch v.Kind() {
	case reflect.Pointer, reflect.Interface:
		if v.IsNil() {
			return nil
		}
		return plainValue(v.Elem())
	case reflect.Bool:
		return v.Bool()
	case reflect.String:
		return v.String()
	case reflect.Int, reflect.Int8, reflect.Int16, reflect.Int32, reflect.Int64:
		return number(float64(v.Int()), strconv.FormatInt(v.Int(), 10))
	case reflect.Uint, reflect.Uint8, reflect.Uint16, reflect.Uint32, reflect.Uint64:
		return number(float64(v.Uint()), strconv.FormatUint(v.Uint(), 10))
	case reflect.Map:
		out := make(map[string]any, v.Len())
		for entries := v.MapRange(); entries.Next(); {
			out[entries.Key().String()] = plainValue(entries.Value())
		}
		return out
	case reflect.Slice:
		if v.Type().Elem().Kind() == reflect.Uint8 {
			return append([]byte{}, v.Bytes()...)
		}
		out := make([]any, v.Len())
		for i := range out {
			out[i] = plainValue(v.Index(i))
		}
		return out
	case reflect.Struct:
		if t, ok := v.Interface().(time.Time); ok {
			return t.UTC().Format("2006-01-02T15:04:05.000Z")
		}
		out := map[string]any{}
		fields(v, out)
		return out
	}
	return fmt.Sprint(v.Interface())
}

// number is exact up to 2^53; a larger one is its decimal text, as the TypeScript runner has it.
func number(f float64, text string) any {
	if math.Abs(f) <= maxSafe {
		return f
	}
	return text
}

// fields adds the JSON fields of a struct: by json tag, omitted when `omitempty` and zero,
// embedded structs inline.
func fields(v reflect.Value, out map[string]any) {
	t := v.Type()
	for i := range t.NumField() {
		f := t.Field(i)
		if !f.IsExported() {
			continue
		}
		name, opts, _ := strings.Cut(f.Tag.Get("json"), ",")
		if name == "-" {
			continue
		}
		fv := v.Field(i)
		if f.Anonymous && name == "" && fv.Kind() == reflect.Struct {
			fields(fv, out)
			continue
		}
		if fv.Kind() == reflect.Pointer && fv.IsNil() || strings.Contains(opts, "omitempty") && fv.IsZero() {
			continue
		}
		out[name] = plainValue(fv)
	}
}

// pick follows a dotted path; `length` is the size of a list, string or bytes.
func pick(v any, path string) any {
	if path == "" || path == "." {
		return v
	}
	for key := range strings.SplitSeq(path, ".") {
		switch node := v.(type) {
		case map[string]any:
			v = node[key]
		case []any:
			if key == "length" {
				return float64(len(node))
			}
			i, err := strconv.Atoi(key)
			if err != nil || i < 0 || i >= len(node) {
				return nil
			}
			v = node[i]
		case string:
			if key != "length" {
				return nil
			}
			return float64(len(node))
		case []byte:
			if key != "length" {
				return nil
			}
			return float64(len(node))
		default:
			return nil
		}
	}
	return v
}

func same(a, b any) bool {
	switch a := a.(type) {
	case []byte:
		b, ok := b.([]byte)
		return ok && bytes.Equal(a, b)
	case []any:
		b, ok := b.([]any)
		if !ok || len(a) != len(b) {
			return false
		}
		for i := range a {
			if !same(a[i], b[i]) {
				return false
			}
		}
		return true
	case map[string]any:
		b, ok := b.(map[string]any)
		if !ok || len(a) != len(b) {
			return false
		}
		for k, av := range a {
			bv, present := b[k]
			if !present || !same(av, bv) {
				return false
			}
		}
		return true
	}
	return a == b
}

func isForm(v any) (string, any, bool) {
	m, ok := v.(map[string]any)
	if !ok || len(m) != 1 {
		return "", nil, false
	}
	for k, arg := range m {
		switch k {
		case "$var", "$add", "$unique", "$fixture", "$file", "$scratch", "$tree", "$bytes":
			return k, arg, true
		}
	}
	return "", nil, false
}

// resolve replaces the value forms inside v.
func resolve(v any, cx *scope) (any, error) {
	switch node := v.(type) {
	case []any:
		out := make([]any, len(node))
		for i, item := range node {
			r, err := resolve(item, cx)
			if err != nil {
				return nil, err
			}
			out[i] = r
		}
		return out, nil
	case map[string]any:
		if key, arg, ok := isForm(node); ok {
			return form(key, arg, cx)
		}
		out := make(map[string]any, len(node))
		for k, item := range node {
			r, err := resolve(item, cx)
			if err != nil {
				return nil, err
			}
			out[k] = r
		}
		return out, nil
	}
	return v, nil
}

func form(key string, arg any, cx *scope) (any, error) {
	if key == "$var" {
		root, rest, _ := strings.Cut(fmt.Sprint(arg), ".")
		raw, ok := cx.vars[root]
		if !ok {
			return nil, fmt.Errorf("$var %s was never captured", root)
		}
		if rest == "" {
			return raw, nil // a handle stays a handle: calls take it back
		}
		return pick(plain(raw), rest), nil
	}
	arg, err := resolve(arg, cx)
	if err != nil {
		return nil, err
	}
	switch key {
	case "$add":
		sum := 0.0
		for _, item := range arg.([]any) {
			f, _ := item.(float64)
			sum += f
		}
		return sum, nil
	case "$unique":
		prefix := arg.(string)
		if _, ok := cx.unique[prefix]; !ok {
			b := make([]byte, 4)
			_, _ = rand.Read(b)
			cx.unique[prefix] = prefix + "-" + hex.EncodeToString(b)
		}
		return cx.unique[prefix], nil
	case "$fixture":
		path, ok := cx.fixtures[arg.(string)]
		if !ok {
			return nil, fmt.Errorf("fixture %v is not provided", arg)
		}
		return path, nil
	case "$file":
		return filepath.Join(cx.files, "fixtures", arg.(string)), nil
	case "$scratch":
		return filepath.Join(cx.scratch, arg.(string)), nil
	case "$bytes":
		n := int(arg.(map[string]any)["length"].(float64))
		out := make([]byte, n)
		for i := range out {
			out[i] = byte(i % 256)
		}
		return out, nil
	}
	dir, err := os.MkdirTemp(cx.scratch, "tree-")
	if err != nil {
		return nil, err
	}
	for path, entry := range arg.(map[string]any) {
		file := filepath.Join(dir, path)
		if err := os.MkdirAll(filepath.Dir(file), 0o755); err != nil {
			return nil, err
		}
		if text, ok := entry.(string); ok {
			err = os.WriteFile(file, []byte(text), 0o644)
		} else {
			err = os.Symlink(entry.(map[string]any)["link"].(string), file)
		}
		if err != nil {
			return nil, err
		}
	}
	return dir, nil
}

func shown(v any) string {
	if b, ok := v.([]byte); ok {
		return fmt.Sprintf("%d bytes %q", len(b), b[:min(len(b), 60)])
	}
	return fmt.Sprintf("%#v", v)
}

// mismatch says why actual does not meet matcher, or returns "".
func mismatch(actual, matcher any, cx *scope) string {
	if m, ok := matcher.(map[string]any); ok && len(m) == 1 {
		for op, raw := range m {
			if !strings.HasPrefix(op, "$") || isFormKey(op) {
				continue
			}
			arg, err := resolve(raw, cx)
			if err != nil {
				return err.Error()
			}
			if ok, known := operator(op, actual, arg); !known {
				return "unknown matcher " + op
			} else if !ok {
				return fmt.Sprintf("%s fails %s %s", shown(actual), op, shown(arg))
			}
			return ""
		}
	}
	want, err := resolve(matcher, cx)
	if err != nil {
		return err.Error()
	}
	if !same(actual, want) {
		return fmt.Sprintf("%s is not %s", shown(actual), shown(want))
	}
	return ""
}

func isFormKey(op string) bool {
	_, _, ok := isForm(map[string]any{op: nil})
	return ok
}

func operator(op string, actual, arg any) (ok, known bool) {
	switch op {
	case "$ne":
		return !same(actual, arg), true
	case "$gt":
		a, isNum := actual.(float64)
		b, _ := arg.(float64)
		return isNum && a > b, true
	case "$length":
		n := pick(actual, "length")
		return n != nil && n == arg, true
	case "$matches":
		s, isStr := actual.(string)
		if b, isBytes := actual.([]byte); isBytes {
			s, isStr = string(b), true
		}
		re, err := regexp.Compile(fmt.Sprint(arg))
		return isStr && err == nil && re.MatchString(s), true
	case "$text":
		if b, isBytes := actual.([]byte); isBytes {
			actual = string(b)
		}
		return actual == arg, true
	case "$exists":
		return (actual != nil) == arg, true
	}
	return false, false
}

// mismatches checks a result against an `expect` object of result path to matcher.
func mismatches(result any, expect map[string]any, cx *scope) []string {
	var found []string
	for path, matcher := range expect {
		if why := mismatch(pick(result, path), matcher, cx); why != "" {
			found = append(found, path+": "+why)
		}
	}
	return found
}
