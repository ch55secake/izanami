# Izanami

Izanami is a local CLI and dashboard for maintaining Rust and Go projects. It uses Git
history to prioritise complex functions you keep changing, shows the commits
behind each finding and suggests where to start a review.

For example, a file might have changed 29 times in 90 days. Izanami can
point to the event handler edited 15 times across five days and leave a
stable function in the same file out of your backlog.

## Quick start

Install Git and download a binary from [GitHub Releases](https://github.com/ch55secake/izanami/releases)
for macOS or Linux (ARM64 or x86-64). To build from a checkout instead,
install stable Rust and a C compiler or run `nix-shell` first.

```sh
cargo build --release --locked
export PATH="$PWD/target/release:$PATH"
```

Run a one-off report on any local Git repository:

```sh
izanami findings /path/to/repo
```

Izanami reads committed files at `HEAD` and local Git history. It skips
uncommitted edits and never builds or runs the inspected project. No server,
AI provider or network connection is required for analysis.

## Keep a backlog

```sh
izanami scan ~/Projects/api       # Register and scan one repository
izanami repo add ~/Projects/cli   # Register another for the next scan
izanami scan                      # Refresh all registered repositories
izanami findings                  # Read the saved backlog
```

Run `izanami dashboard` and open the printed URL (by default
`http://127.0.0.1:7331`). Filter the queue by repository, priority or type.
Select a finding to inspect its evidence, dismiss it with a reason or
reopen it. The CLI and dashboard share the same ranking and decisions.

**Scan history** shows the last 12 saved source scans per repository.
Counts include dismissed hotspots and exclude imported dependencies. Partial
scans can undercount; the queue flags older findings retained as stale.

The dashboard listens only on loopback and bundles its own assets. Use
`--port 0` to pick a free port and Ctrl+C to stop it. After running
`izanami scan` or importing a report, click **Refresh** to reload SQLite.

To review a finding in the terminal, use its ID:

```sh
izanami show 1 --json
izanami dismiss 1 --reason "Intentional event dispatcher"
izanami findings --all
izanami reopen 1
```

You can also [import dependency reports](docs/dependencies.md) from Cargo and
Go tools. Use `--save` to add eligible reviews to the backlog.

Use `izanami regressions . current.json --baseline previous.json` to
[compare CI runs](docs/regressions.md) for binary growth, slow tests,
platform failures and changes in captured fixture outputs.

Scans reuse unchanged code analysis. SQLite stores measurements, Git references
and review decisions in `$XDG_DATA_HOME/izanami/backlog.sqlite3`, falling back
to `~/.local/share/izanami/backlog.sqlite3`. Set `IZANAMI_DB` to choose another file.

## One-off reports

| Command | What it shows |
| --- | --- |
| `izanami findings <repo>` | Up to five functions worth reviewing, with evidence and suggested work |
| `izanami hotspots <repo>` | The ten most frequently changed files in the last 90 days |
| `izanami complexity <repo>` | Function-level complexity, nesting, size and parameter counts |
| `izanami duplicates <repo>...` | Matching implementations within or across repositories and their joint edits |
| `izanami architecture <repo>` | Dependency paths that violate [explicit module boundaries](docs/architecture.md) |
| `izanami states <repo>` | Guarded writes to Rust and Go state fields and violations of [transition rules](docs/states.md) |
| `izanami docs <repo>` | Broken Markdown links and [outdated CLI examples](docs/documentation.md) |

These commands leave the saved backlog untouched. All except `hotspots`
support `--json` for the full report.

See the [analysis reference](docs/analysis.md) for ranking rules and
limitations, or [contributing](CONTRIBUTING.md) for development and releases.
