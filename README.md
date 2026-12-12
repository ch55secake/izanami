# Izanami

Evidence-backed maintenance tasks across your repositories.

With stable Rust, Git and a C compiler installed (or inside `nix-shell`):

## Keep a local maintenance backlog

```sh
cargo build --release --locked
export PATH="$PWD/target/release:$PATH"

izanami repo add ../caelum
izanami repo add ../orbit
izanami scan
izanami repo list
izanami findings
```

`scan <path>` registers and scans one Git root. `scan` refreshes all registered
roots. Each repository is saved independently, so a missing checkout won't
block the rest. Use `repo remove <repository-id>` to stop tracking a root
without deleting its history. Register one worktree per local Git repository.

`findings` reads the saved backlog without accessing Git. Use a finding ID
from that list to review or dismiss a candidate:

```sh
izanami show 1
izanami show 1 --json
izanami dismiss 1 --reason "Intentional dispatch logic"
izanami findings --all
izanami reopen 1
```
You can also [import dependency reports](docs/dependencies.md) from Cargo and
Go tools. Use `--save` to add eligible reviews to the backlog.

The backlog ranks active findings across repositories using the same policy
as a one-off report. `--all` also includes dismissed items. `--json` returns
full evidence; `show --json` includes earlier occurrences. Finding IDs and
dismissals follow the repository, rule, path and qualified function name
across revisions and line shifts. Renaming the function or moving files can
create a new ID.

Identical consecutive reports refresh the check time. A changed revision or
changed evidence creates a new snapshot, including when edits age out of the
90-day window. A complete scan retires missing candidates; a shallow or
partially parsed scan retains earlier evidence and marks it stale. Retired
findings remain available by ID and can return if they qualify again.

The SQLite database defaults to `$XDG_DATA_HOME/izanami/backlog.sqlite3`
or `~/.local/share/izanami/backlog.sqlite3`. Set `IZANAMI_DB` to override
the file location. It stores local paths, Git references, measurements and
review decisions, not repository contents.

### Incremental scans

`scan` reuses function measurements and token fingerprints from SQLite.
The cache is shared across registered roots by Git blob ID and language.
Changes to the source analyser or locked dependencies invalidate old entries.
Each run still checks the selected revision, reads the rolling Git history
and ranks findings again. Identical results keep the same snapshot and
dismissals.

The scan summary shows cache hits and parses. A hit can come from an earlier
scan or from the current scan (for example, when `HEAD` is also the newest
historical version). The first scan can take longer as it indexes functions
that may become candidates later. Only successful analyses are cached, with
a limit of 20,000 entries and 256 KiB per entry.

Use `izanami scan --no-cache` to bypass cache reads and writes while still
saving results. One-off `complexity`, `findings <path>` and `duplicates`
reports remain independent of SQLite.

## Review a repository without saving a scan

```sh
cargo run --release -- findings ../orbit
cargo run --release -- findings ../caelum --json
cargo run --release -- complexity ../orbit
```

`findings <path>` shows up to five Rust and Go functions worth reviewing, with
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

## Compare implementations

```sh
izanami duplicates ../orbit
izanami duplicates ../caelum ../glance ../orbit --json
```

This one-off report compares whole Rust and Go function bodies within and
across the selected Git roots. It pins each `HEAD` and shows the qualified
name, path and line range for every copy. Supply one worktree per repository.
The command does not register roots or write to the saved backlog.

- **Exact** means matching body syntax and tokens, ignoring comments and
  whitespace. Function names and signatures are outside the comparison.
- **Candidate** means the bodies match after consistently replacing simple
  parameter and local variable names. Within a group, copies with the same
  variant number are exact matches. Different numbers need closer review.

Matching is language-specific and requires at least 60 body tokens. Calls,
operators and literal values matter. The analyser does not resolve types,
shadowing or macros. It skips enclosing bodies containing named inner
functions and considers those inner functions separately.

For groups with multiple copies in one repository, Izanami counts commits
editing **all** local copies versus **any** local copy in the past 90 days.
This uses the same function history as `findings`, including signature edits.
It excludes bulk edits to more than 20 tracked Rust or Go files. Git histories
from different repositories are never combined.

Groups with at least three joint edits across at least two UTC days, accounting
for half or more of the observed edits, get a review suggestion and rank first.
JSON includes the joint commit IDs. Use them to check whether the copies really
need to evolve together before introducing a shared abstraction.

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
