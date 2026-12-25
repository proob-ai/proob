package interval

import (
	"testing"

	"pgregory.net/rapid"
)

func covers(in []Interval, x int) bool {
	for _, i := range in {
		if i.Lo <= x && x < i.Hi {
			return true
		}
	}
	return false
}

// TestMergeKeepsEveryPoint is the approved property.
//
// proob:01K8V5NQ4A0F3R7Y2M9D6P1XGA
func TestMergeKeepsEveryPoint(t *testing.T) {
	rapid.Check(t, func(t *rapid.T) {
		in := intervals().Draw(t, "in")
		out := Merge(in)
		for i := 1; i < len(out); i++ {
			if out[i-1].Hi >= out[i].Lo {
				t.Fatalf("%v and %v are not disjoint", out[i-1], out[i])
			}
		}
		for x := -51; x <= 71; x++ {
			if covers(in, x) != covers(out, x) {
				t.Fatalf("%d is covered by only one of input and output", x)
			}
		}
	})
}

// proob:01K8V5NQ4A0F3R7Y2M9D6P1XGB
func TestClampStaysInRange(t *testing.T) {
	rapid.Check(t, func(t *rapid.T) {
		lo := rapid.IntRange(-100, 100).Draw(t, "lo")
		hi := rapid.IntRange(lo, 100).Draw(t, "hi")
		x := rapid.IntRange(-200, 200).Draw(t, "x")
		if got := Clamp(x, lo, hi); got < lo || got > hi {
			t.Fatalf("Clamp(%d, %d, %d) = %d", x, lo, hi, got)
		}
	})
}

// proob:01K8V5NQ4A0F3R7Y2M9D6P1XGC
func TestMergeOfNothing(t *testing.T) {
	if got := Merge(nil); len(got) != 0 {
		t.Fatalf("Merge(nil) = %v", got)
	}
}
