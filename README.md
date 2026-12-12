# Izanami

Evidence-backed maintenance tasks across your repositories.

## Review maintenance candidates

With stable Rust, Git and a C compiler installed (or inside `nix-shell`):

```sh
cargo run --release -- findings ../orbit
cargo run --release -- findings ../caelum --json
cargo run --release -- complexity ../orbit
```

`findings` shows up to five Rust and Go functions worth reviewing, with
the revision, source range, evidence, uncertainty and a suggested next step.
`--json` returns every candidate and its supporting commit IDs. An empty
report is a valid result. Use `complexity` (also available with `--json`)
to see individual measurements, including stable functions.

### What qualifies?

The initial policy requires **all** the following in the last 90 days:

| Signal | Medium | High |
| --- | ---: | ---: |
| Current cognitive complexity | 30 | 50 |
| Maximum control-flow nesting | 3 | 3 |
| Commits editing the function | 6 | 8 |
| Distinct UTC days with edits | 3 | 4 |

These are provisional review thresholds, not quality grades. Within each
priority, more active days rank first, then more edits, then higher cognitive
complexity. Ties retain Git tree and source order.

The scan pins `HEAD` and compares syntax tokens before and after each
non-merge commit. It counts edits to the signature or body, ignoring layout,
comments, the initial addition and changes to neighbouring functions. History
is matched by path and qualified name, including the receiver or Rust impl.
Renames, missing or ambiguous identities, shallow clones and unparseable
versions can shorten the history. Reused names can conflate implementations.
The report identifies shallow history and parse failures in inspected files.

### Reading the measurements

These are syntax-based approximations. Izanami reads committed Git blobs
without building the project, expanding macros or evaluating build flags.

- **COG** adds one plus enclosing control-flow depth for a conditional,
  loop, `match`, `switch` or `select`. An `else`, `else if`, Rust `let else`
  or contiguous group of the same `&&` or `||` adds one. A flat dispatcher
  counts once, regardless of its number of cases.
- **CYC** starts at one, adding one per conditional, loop, `let else`,
  boolean operator, non-default Go case or Rust match arm after the first.
  `?` and pattern guards have no separate increment.
- **DEPTH** is maximum control-flow nesting. **BRANCHES** counts conditions,
  loops, `let else` and individual arms/cases, including defaults.
- **CODE** counts lines where a non-comment token starts. **PARAMS** excludes
  receivers. Named inner functions are separate; closures belong to their
  enclosing function.

Both reports exclude common generated markers, vendor and test paths,
Go test files and direct Rust `#[test]` and `#[cfg(test)]` items. These
filters are heuristic. Review the suggested scope before acting: complexity
and repeated edits do not establish a defect.

## Find frequently changed files

With Git and stable Rust installed:

```sh
cargo run -- hotspots ../caelum
```

Lists up to ten files present at HEAD ranked by the number of non-merge
commits touching each path in the last 90 days. Ties sort by path. Renames
start a new count. The report uses available local history, ignores working
tree edits and does not execute project code. High churn is a prompt for
review, not evidence that a file needs refactoring.

See [CONTRIBUTING.md](CONTRIBUTING.md) for development and releases.
