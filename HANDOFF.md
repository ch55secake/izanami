# Refinery

Work in `~/Projects/refinery`. The first Rust CLI reports Git churn. Run
`cargo test` and try `cargo run -- hotspots ../caelum` before extending it.
On Nix, enter `nix shell nixpkgs#cargo nixpkgs#rustc` first.

The goal is a prioritised maintenance backlog across selected repositories.
Start by combining change frequency with function complexity for Rust and Go.
Show the revision, source location, contributing measurements, uncertainty
and a concrete next step. Compare frequently edited complex functions with
stable ones. Avoid treating generated files and lockfiles as refactoring tasks.

Use the GitHub issues to plan the catalogue, duplicate detection, architecture
rules, documentation checks and performance history. Keep analysis local and
deterministic first. Later, let users send reviewed tasks to Caelum, verify
changes with Nova and review PRs in Glance. Discuss the finding format and
prioritisation with the user before adding persistence or a dashboard.
