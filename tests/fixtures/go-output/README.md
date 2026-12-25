What one failing test printed under `go test -json` (the `Output` of its
events), from Go 1.25.0, rapid v1.3.0 and testify v1.12.1. Only the paths are
changed: the project is `/repo`, the module cache `/go/mod`, Go `/go/root`.

- `require.txt`, `assert.txt`: testify inside `rapid.Check`; `assert` failed twice.
- `panic.txt`: an index out of range in `lib/lib.go`, called from the property.
- `setup-panic.txt`: a helper that panics before `rapid.Check` is reached.
