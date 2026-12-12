# Analysis reference

Izanami reads committed Git blobs. Each command pins the selected repository's
`HEAD` before analysis, ignores working-tree edits and uses available local
history. It does not run the inspected project's code.

## Function hotspots

`izanami findings <path>` shows up to five Rust and Go functions worth
reviewing. Add `--json` for every candidate and its supporting commit IDs.
`izanami complexity <path>` includes measurements for stable functions too.

### Selection and ranking

Each priority requires **all** the following minimums. Edit counts and
active days cover the last 90 days.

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

## Duplicate implementations

`izanami duplicates <root>...` compares whole Rust and Go function bodies within and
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

## File activity

`izanami hotspots <path>` lists up to ten files present at `HEAD`, ranked by
non-merge commits touching each path in the last 90 days. Ties sort by path.
Renames start a new count. Unlike function analysis, this includes all file
types, including lockfiles and documentation.

## Saved backlog

`scan <path>` registers and scans one Git root. `scan` refreshes all registered
roots. Each repository is saved independently, so a missing checkout won't
block the rest. Register one worktree per local Git repository. Use `repo list`
to find a repository ID and `repo remove <id>` to stop tracking it without
deleting its history.

`findings` reads the saved backlog without accessing Git. `--all` includes
dismissed items. `show <id> --json` includes earlier occurrences. Finding IDs
and dismissals follow the repository, rule, path and qualified function name
across revisions and line shifts. Renaming a function or moving files can
create a new ID.

Identical consecutive reports refresh the check time. A changed revision or
changed evidence creates a new snapshot, including when edits age out of the
90-day window. A complete scan retires missing candidates; a shallow or
partially parsed scan retains earlier evidence and marks it stale. Retired
findings remain available by ID and can return if they qualify again.

### Incremental scans

`scan` reuses function measurements and token fingerprints from SQLite.
The cache is shared across registered roots by Git blob ID and language.
Changes to the source analyser or locked dependencies invalidate old entries.
Each run still reads the rolling Git history and ranks findings again.

The scan summary shows cache hits and parses. A hit can come from an earlier
scan or from the current scan (for example, when `HEAD` is also the newest
historical version). The first scan can take longer as it indexes functions
that may become candidates later. Only successful analyses are cached, with
a limit of 20,000 entries and 256 KiB per entry.

Use `izanami scan --no-cache` to bypass cache reads and writes while still
saving results. One-off reports remain independent of SQLite.
