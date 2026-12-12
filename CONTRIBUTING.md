# Contributing

Use stable Rust and Git, or run `nix-shell` with nixpkgs on your Nix path.
Run `cargo fmt --all --check`, `cargo clippy --locked --workspace --all-targets -- -D warnings`
and `cargo test --locked --workspace`. CI runs unit tests separately from
the CLI integration tests on Linux and macOS. The required `rust-ci` check
collects their results and the checks below.

- Dependencies: `cargo audit` checks the lockfile against RustSec.
- Workflows: `actionlint` and `shellcheck .github/smoke.sh`.
- Release policy: `python3 .github/test_version.py -v`.
- Release binary: `cargo build --locked --release` then `bash .github/smoke.sh`
  from the repository root. The smoke test checks the committed documentation
  and uses a temporary backlog. Update the [help fixture](.izanami/help.json)
  when changing commands or flags.

Open a focused PR against `main`. Use Conventional Commits for commits and the
PR title. The title becomes the squash commit. Resolve review threads and
update your branch before merging.

## Releases

Only pushes to `main` start the release workflow. It runs CI before selecting
a tag or packaging binaries. The first release is `v0.1.0`. Subsequent GitHub
release tags follow squash titles since the last stable tag: `fix:` and
`perf:` bump patch, `feat:` bumps minor, and `!` before the colon bumps major.
The highest bump wins. Other titles alone skip publication.

Git tags version the distributed CLI independently of the unpublished Cargo
package. Download the archive for your host and `SHA256SUMS` from the GitHub
release. Verify with `shasum -a 256 -c SHA256SUMS --ignore-missing` on systems
that support it, or compare `shasum -a 256 <archive>` with the matching entry.
