package interval

import "pgregory.net/rapid"

// intervals generates up to ten non-empty intervals.
func intervals() *rapid.Generator[[]Interval] {
	return rapid.SliceOfN(rapid.Custom(func(t *rapid.T) Interval {
		lo := rapid.IntRange(-50, 50).Draw(t, "lo")
		return Interval{lo, lo + rapid.IntRange(1, 20).Draw(t, "length")}
	}), 0, 10)
}
