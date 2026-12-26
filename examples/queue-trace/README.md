# Does a recorded run follow the design?

A small job queue: jobs wait in line, one worker takes the first one, and
finishes it before it takes the next. `Queue.tla` states that design in TLA+.
The two recordings are what a real queue might have logged, one JSON object
per line, in order. proob asks TLC, the TLA+ model checker, whether the design
allows each recording.

You need Java 11 or later and the `tla2tools.jar` named in
[`tools/tla.toml`](../../tools/tla.toml):

```sh
export PROOB_TLA2TOOLS=/path/to/tla2tools.jar
cd examples/queue-trace
proob run check Queue.trace.toml --journals recordings-good    # exit 0
proob run check Queue.trace.toml --journals recordings-bad     # exit 1
```

In the bad one the worker takes job `b` while it still holds job `a`:

```text
proob run check Queue.trace.toml: recorded runs against the design (local run, not evidence)
known-bad  Queue.known-bad.jsonl: rejected at event 3, as it must be
           it never reached finish, so it shows nothing about how those are mapped
DIVERGES   tuesday.jsonl: event 4 of 6 does not fit the design (line 4, order 4, kind `claim`)
  the recording says    {"seq": 4, "kind": "claim", "job": "b"}
  the design allowed    `add`, such as event 1; or `finish`, such as event 5
  the design's state after the 3 events before it (if more than one is possible, the first found):
    done = {}
    held = "a"
    waiting = <<"b">>
```

The known-bad recording ends at a `claim`, so it tries the operators for `add` and
`claim` only. A `FinishEv` that compares nothing would go unnoticed: read each
operator in `QueueTrace.tla` as part of the design.

In a state, `<<…>>` is a list and `{…}` a set.

| File | What it is |
|---|---|
| `Queue.tla` | the design |
| `QueueTrace.tla` | what each recorded event means in the design |
| `QueueTrace.cfg` | the values the design's constants have in a recording |
| `Queue.trace.toml` | names the files above, the recordings, and the operator for each event kind |
| `Queue.known-bad.jsonl` | a recording the check must reject; if it is accepted, the check proves nothing and proob gives no result |

To see that last rule at work, change `Claim /\ held' = e.job` to `Claim` in
`QueueTrace.tla`: the check no longer compares which job was taken, and proob
says so instead of passing.
