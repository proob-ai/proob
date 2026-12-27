# Go tests

Read `conventions.md` first: what it says of the token and of generators holds here too.

## Go: rapid through `go test`

A comment line holding only the token, above a top-level test function of a `_test.go` file;
only blank lines and comments may stand between (from `tests/fixtures/go-repo`):

```go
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
```

The module needs rapid v1.3.0 or later: `go get pgregory.net/rapid@v1.3.0` when `go.mod` lacks
it, and say so in the PR. One `rapid.Check` per bound test. Name every draw: the counterexample
lists them by name. A test without `rapid.Check` runs once and proob records no count for it.

Not a bound test: a method (testify suites), `FuzzXxx`, `TestMain`, a helper. Forbidden inside
one: `t.Skip` (also in a subtest), `flag.Set("rapid.checks", …)`, and `flag.Set("rapid.seed", …)`:
with a fixed seed every run repeats the same cases, and the seed proob prints was not used.
Inside `rapid.Check`, use the inner `t` for everything, also for testify (`require.Equal(t, …)`):
with the outer one rapid neither shrinks nor prints the example. Build valid inputs there instead
of skipping bad ones: rapid gives up when too many are skipped, and the check ends as `errored`. When the scoped code is behind a build tag, the test file needs the same
tag, and `run check` needs `GOFLAGS=-tags=<tag>`; say so in the PR, since the workflows need it too.

Binding set: the test's file and the `_test.go` files of its directory that can change what it does:
each that declares a name (or a method of a type) used in a file already in the set, and each that
acts without being named: `TestMain`, `init`, a package-level `var` set by a call, a blank import, a
method on a type of the code under test. Helpers in another package, `testdata` and `//go:embed`
files are not in it. Keep the test's helpers in a file of their own, so edits for other tests do not
reopen the approval. Strength is not measured for Go yet, so the property stays at `strength pending`.
