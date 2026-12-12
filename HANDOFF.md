# Izanami

Work in `~/Projects/izanami`. Run `cargo test --locked` and try
`cargo run --release -- findings ../caelum` before extending the CLI.
On Nix, enter `nix-shell` first.

The goal is a prioritised maintenance backlog across selected repositories.
`hotspots` reports file activity, `complexity` measures Rust and Go functions,
and `findings` combines complexity with function edits. See README.md for the
initial thresholds and limitations. Review the top results against real
projects and stable controls before adjusting the selection policy.

Use the GitHub issues to plan the catalogue, duplicate detection, architecture
rules, documentation checks and performance history. Keep analysis local and
deterministic first. Later, let users send reviewed tasks to Caelum, verify
changes with Nova and review PRs in Glance. Discuss the finding format and
prioritisation with the user before adding persistence or a dashboard.
