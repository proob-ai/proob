// Package interval merges half-open intervals.
package interval

import "sort"

// Interval is the points from Lo up to, but not including, Hi.
type Interval struct{ Lo, Hi int }

// Merge returns sorted, disjoint intervals that cover exactly the points of in.
func Merge(in []Interval) []Interval {
	sorted := append([]Interval(nil), in...)
	sort.Slice(sorted, func(i, j int) bool { return sorted[i].Lo < sorted[j].Lo })
	var out []Interval
	for _, next := range sorted {
		if last := len(out) - 1; last >= 0 && next.Lo <= out[last].Hi {
			out[last].Hi = max(out[last].Hi, next.Hi)
		} else {
			out = append(out, next)
		}
	}
	return out
}

// Clamp keeps x within lo and hi. It has a bug on purpose: it forgets hi.
func Clamp(x, lo, hi int) int {
	return max(x, lo)
}
