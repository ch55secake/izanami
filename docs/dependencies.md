# Review unused dependencies

`izanami dependencies` checks an existing tool report against the manifests
committed at `HEAD`. It shows where each dependency is declared and why it
does or doesn't qualify for review. Izanami never runs the dependency tool,
builds the project or edits a manifest.

Use the **full commit ID recorded with the report** for `$REVISION`. Izanami
checks that it matches the selected Git root's `HEAD`. The revision and
build settings come from you or your CI job; the tool output alone doesn't
prove which code or settings were used.

## Cargo

Pass a single JSON document from `cargo machete --json` or
`cargo udeps --output json`. Manifest paths must be relative to the Git root
or absolute paths under that root. If a CI job used a different checkout
location, make the paths repository-relative before importing.

```sh
izanami dependencies ~/Projects/api machete.json \
  --tool cargo-machete --revision "$REVISION" --json

izanami dependencies ~/Projects/api udeps.json \
  --tool cargo-udeps --revision "$REVISION" \
  --target x86_64-unknown-linux-gnu --features default,tls --save
```

`--target` and `--features` describe the report's scope. Use `default`, `all`
or a comma-separated feature list as appropriate. Omit unknown settings to
keep the results informational. These labels don't change how a tool ran.

Only unambiguous runtime dependencies with both settings supplied qualify
for the backlog. Optional, feature-referenced, workspace-inherited and
target-specific dependencies stay in the report, as do build and development
dependencies. A name declared in multiple tables also stays out of the
backlog.

## Go

Pass the standard output of `go mod tidy -diff` for one module. For a nested
module, supply its repository-relative `--manifest` (default: `go.mod`).

```sh
izanami dependencies ~/Projects/api tidy.diff \
  --tool go-mod-tidy --revision "$REVISION" --manifest services/auth/go.mod
```

Izanami applies the `go.mod` diff in memory and compares requirements by
module path. Only removed direct requirements qualify. Version changes,
moves between blocks, changes to indirect status and `go.sum` edits don't
count as removals. Unsupported manifest directives cause an error.

## Saving reviews

Previewing a report leaves SQLite untouched. Add `--json` to see all
observations, including the `excluded` reason for informational results.
`--save` registers the repository and saves eligible reviews at low priority.
Inspect them with `izanami findings` and `izanami show <id>`. Check other
build configurations and generated code before removing a dependency.

By default an import is partial: previously reported items missing from the
new report stay active and are marked stale. Add **`--save --complete`** only
for a complete, successful check of the entire Cargo repository or selected
Go module. This retires absent reviews for the same tool, target, feature set
and Go manifest. An empty tidy report or `{}` from cargo-machete can therefore
retire reviews. Don't mark a failed or interrupted tool run complete.

Repeated identical imports reuse the same snapshot. IDs and dismissals
follow the declaration name, manifest path and report context across line
shifts. A `scan` or import at a different revision marks older dependency
evidence stale. Only a matching dependency import can refresh or retire it.
