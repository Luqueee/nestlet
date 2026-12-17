package model

import (
	"regexp"
	"slices"
	"sync"
)

var patterns sync.Map

// matches reports whether the whole of s matches pattern.
func matches(pattern, s string) bool {
	re, ok := patterns.Load(pattern)
	if !ok {
		re, _ = patterns.LoadOrStore(pattern, regexp.MustCompile("^(?:"+pattern+")$"))
	}
	return re.(*regexp.Regexp).MatchString(s)
}

// oneOf reports whether s is one of values.
func oneOf(s string, values ...string) bool { return slices.Contains(values, s) }
