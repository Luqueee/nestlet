package main

import (
	"testing"
	"time"
)

func scopeWith(vars map[string]any) *scope {
	return &scope{vars: vars, unique: map[string]string{}, scratch: "/tmp", fixtures: map[string]string{}}
}

type capture struct {
	Name    string    `json:"name"`
	Size    uint64    `json:"sizeBytes"`
	Tags    []string  `json:"tags"`
	Note    string    `json:"note,omitempty"`
	Made    time.Time `json:"createdAt"`
	Missing *int32    `json:"exit,omitempty"`
}

func TestPlainFollowsJSONShape(t *testing.T) {
	got := plain(&capture{Name: "v", Size: 1 << 60, Made: time.UnixMilli(1704164645000)}).(map[string]any)
	if got["sizeBytes"] != "1152921504606846976" || got["createdAt"] != "2024-01-02T03:04:05.000Z" {
		t.Fatalf("%v", got)
	}
	if _, present := got["note"]; present {
		t.Fatal("omitempty field present")
	}
	if _, present := got["exit"]; present {
		t.Fatal("nil optional present")
	}
	if tags, ok := got["tags"].([]any); !ok || len(tags) != 0 {
		t.Fatalf("a nil list must be empty: %v", got["tags"])
	}
}

func TestValueFormsAndMatchers(t *testing.T) {
	cx := scopeWith(map[string]any{"host": &capture{Name: "h", Size: 70}})
	one, _ := resolve(map[string]any{"$unique": "vol"}, cx)
	two, _ := resolve(map[string]any{"$unique": "vol"}, cx)
	if one != two {
		t.Fatal("$unique must repeat within a scenario")
	}
	sum, err := resolve(map[string]any{"$add": []any{map[string]any{"$var": "host.sizeBytes"}, 1.0}}, cx)
	if err != nil || sum != 71.0 {
		t.Fatalf("%v %v", sum, err)
	}
	if _, err := resolve(map[string]any{"$var": "nope"}, cx); err == nil {
		t.Fatal("an uncaptured $var must fail")
	}
	b, _ := resolve(map[string]any{"$bytes": map[string]any{"length": 300.0}}, cx)
	if bs := b.([]byte); bs[255] != 255 || bs[256] != 0 {
		t.Fatal("$bytes must count modulo 256")
	}
	for matcher, actual := range map[string]any{"$ne": "x", "$gt": 5.0, "$length": []any{1.0, 2.0}, "$matches": "abc", "$text": []byte("t"), "$exists": 1.0} {
		arg := map[string]any{"$ne": "y", "$gt": 4.0, "$length": 2.0, "$matches": "^a", "$text": "t", "$exists": true}[matcher]
		if why := mismatch(actual, map[string]any{matcher: arg}, cx); why != "" {
			t.Errorf("%s: %s", matcher, why)
		}
	}
	if why := mismatch(3.0, map[string]any{"$gt": 4.0}, cx); why == "" {
		t.Fatal("$gt passed a smaller number")
	}
	if why := mismatch(map[string]any{"a": 1.0}, map[string]any{"a": 1.0, "b": 2.0}, cx); why == "" {
		t.Fatal("objects of different keys are not equal")
	}
}
