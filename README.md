# Refinery

Evidence-backed maintenance tasks across your repositories.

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

See [HANDOFF.md](HANDOFF.md) for the next milestone.
