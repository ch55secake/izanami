# Izanami

Work in `~/Projects/izanami`. Run `cargo test --locked` and try
`cargo run --release -- findings ../caelum` before extending the CLI.
On Nix, enter `nix-shell` first.

The goal is a prioritised maintenance backlog across selected repositories.
`hotspots` reports file activity, `complexity` measures Rust and Go functions,
and `findings` combines complexity with function edits. See docs/analysis.md for the
initial thresholds and limitations. Review the top results against real
projects and stable controls before adjusting the selection policy.

`scan <root>` registers and saves a repository in SQLite. `scan` refreshes
the catalogue; `findings` without a path reads the backlog. Use a temporary
`IZANAMI_DB` for development. Preserve finding IDs, dismissals and historical
evidence; incomplete scans must not retire earlier findings.
Saved scans cache per-blob measurements and fingerprints, never history or
rankings. Compare a warm scan with `scan --no-cache` when changing analysis.

`dashboard` serves the saved backlog on loopback. Keep its ordering and
evidence in sync with `findings --all --json` and `show <id> --json`.
Refresh reads SQLite. Check the snapshot and prior decision before writing a
review. History counts source observations, including dismissed findings.

`duplicates <root>...` is a read-only comparison of function bodies and
joint edits. Keep exact matches distinct from renamed candidates. Review
the joint commits before promoting a group into a persistent task.

`dependencies` reads captured reports against committed manifests. See
[dependency imports](docs/dependencies.md) for supported formats and the
scope of `--complete`. Keep imports independent of function scan coverage.

`regressions` compares [captured CI reports](docs/regressions.md) by exact
platform, toolchain and profile. Keep saved CI history independent of scans.
Never run a fixture or infer a failure from a missing result.

`architecture` checks [explicit module boundaries](docs/architecture.md)
against a pinned tree. Keep each rule scoped to one crate or Go module.
Ambiguous or missing modules must not turn into clean `--check` results.

`states` reports [guarded state changes](docs/states.md) in same-file Rust and
Go methods. Only explicit rules establish violations. Keep unknown writes
separate from disallowed transitions and never infer edges from source order.

`docs` checks [Markdown and CLI examples](docs/documentation.md) at `HEAD`.
Keep `.izanami/help.json` in sync with Clap when changing Izanami commands.
Never run examples or commands from inspected repositories.

Use the GitHub issues to plan the catalogue, duplicate detection, architecture
rules, documentation checks and performance history. Keep analysis local and
deterministic first. Later, let users send reviewed tasks to Caelum, verify
changes with Nova and review PRs in Glance. Discuss backlog quality and
prioritisation with the user before expanding the queue.
