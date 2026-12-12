# Check state transitions

```sh
izanami states .
izanami states . --json
```

By default, Izanami looks for a state field with at least one direct write
guarded by a named state of that same field. It reads the committed Git tree
at `HEAD`. It does not compile the project, execute its code or update the
backlog.

For example, a Rust job might restart after completion:

```rust
enum Phase { Queued, Running, Done }
struct Job { phase: Phase }

impl Job {
    fn retry(&mut self) {
        if let Phase::Done = self.phase {
            self.phase = Phase::Queued;
        }
    }
}
```

Izanami reports `Done -> Queued`, the method, and the guard and write lines.
Discovery alone cannot tell whether retries are intentional. To make `Done`
terminal, commit `.izanami/states.json` with the allowed destinations for
each state:

```json
{
  "machines": [{
    "path": "src/job.rs",
    "owner": "Job",
    "field": "phase",
    "type": "Phase",
    "transitions": [
      { "from": "Queued", "to": ["Running"] },
      { "from": "Running", "to": ["Done"] },
      { "from": "Done", "to": [] }
    ]
  }]
}
```

```sh
izanami states . --check --json
izanami states . --rules /path/to/proposed-states.json
```

A policy scopes analysis to the listed files, owners and fields. `--rules`
overrides the committed policy. Each state needs exactly one `from` entry.
Destinations must be declared, including self-transitions. An allowed edge
is permission, not a requirement that the edge appear in code.

The example now produces a violation at the assignment. Remove the restart
or explicitly permit `Queued` as a destination from `Done`. The check also
compares the field type and state names to detect renamed, removed or newly
introduced states.

`--check` requires a policy. It exits unsuccessfully on violations **or**
incomplete evidence, including a missing type, no direct writes, an
unreadable source file or an unresolved write. In JSON, `violations` contains
policy mismatches and `diagnostics` explains gaps. A `null` endpoint (`?` in
text) means unknown, not an illegal transition.

## What counts as evidence

- **Rust:** a top-level enum, named struct field and inherent or trait
  implementation in one file. Recognised guards include `match self.phase`,
  `if let Phase::Running(_) = &self.phase` and `if self.phase == Phase::Done`.
  Unit, tuple and struct variants must use the declared type name.
- **Go:** a named type, typed constants (including a plain `iota` block),
  struct field and receiver methods in one file. Use the same policy format
  with the Go type and constant names. For example, `case Queued: j.phase =
  Running` in `switch j.phase` records `Queued -> Running`. Equality checks
  such as `if j.phase == Queued` also work.
- Guards must identify a single source. Wildcards, multiple patterns,
  computed destinations and unconditional writes can leave endpoints
  unknown. An intervening receiver call or write can invalidate a guard.
  A Go method with fallthrough or a possible shadowed name is ambiguous.

This is a source-level contract check, not a compiler or a proof of runtime
reachability. It compares names, not numeric constant values. It does not
follow aliases, macros, calls, constructors, other files or mutations through
other variables. Test and generated files use the same exclusions as the
complexity report. Review conditional compilation and indirect updates
separately.
