# Contributing

Use stable Rust and Git, or run `nix-shell` with nixpkgs on your Nix path.
Run `cargo fmt --all --check`, `cargo clippy --locked --workspace --all-targets -- -D warnings`
and `cargo test --locked --workspace`. Run `actionlint` after workflow changes.

Open a focused PR against `main`. Use Conventional Commits for commits and the
PR title. The title becomes the squash commit. Resolve review threads and
update your branch before merging.

## Releases

After CI passes on `main`, the first release is `v0.1.0`. Subsequent GitHub
release tags follow squash titles since the last stable tag: `fix:` and
`perf:` bump patch, `feat:` bumps minor, and `!` before the colon bumps major.
The highest bump wins. Other titles alone skip publication.

Git tags version the distributed CLI independently of the unpublished Cargo
package. Download the archive for your host and `SHA256SUMS` from the GitHub
release. Verify with `shasum -a 256 -c SHA256SUMS --ignore-missing` on systems
that support it, or compare `shasum -a 256 <archive>` with the matching entry.
