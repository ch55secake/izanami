# Check module boundaries

`izanami architecture` traces dependencies inside a Rust crate or Go module.
It checks only the boundaries you define. Each violation includes a shortest
path with the file, line and reference for every step.

## Define a policy

Put the following example in `rules.json` and adapt the names to your project.
Each entry in `deny` forbids dependencies **from** a caller **to** a target.
Keep only the rules that apply to your repository.

```json
{
  "deny": [
    {
      "name": "domain-independent-of-storage",
      "root": "crates/core/src/lib.rs",
      "from": "crate::domain::**",
      "to": "crate::storage::**",
      "transitive": true
    },
    {
      "name": "cli-uses-service-api",
      "root": "go.mod",
      "from": "example.org/app/cmd/cli",
      "to": "example.org/app/internal/storage"
    }
  ]
}
```

```sh
izanami architecture /path/to/repo --rules rules.json
```

- `name` must be unique. `root` is the repository-relative path to the Rust
  crate's entry point or the Go module's `go.mod`. A repository can have
  several roots. Dependencies never cross from one graph to another.
- Rust names start at `crate`; Go names use the full package import path.
  Names match exactly. Append `::**` (Rust) or `/**` (Go) to include the
  named module **and** its descendants. `ui/**` won't match `ui2`.
- By default only direct references count. With `transitive: true`, a chain
  like `domain -> service -> storage` also violates the first rule. The
  report shows one shortest path per source and target, breaking ties by
  module name. Multiple references between the same modules use the first
  path and line in sorted order.

## Use a versioned policy

Commit the policy as `.izanami/architecture.json` in the inspected repository.
Without `--rules`, both the policy and the source files come from the same
`HEAD` revision. An explicit `--rules` file lets you try a change locally
without committing it. Neither mode builds the project or opens SQLite.

```sh
izanami architecture /path/to/repo --json
izanami architecture /path/to/repo --check
```

`--json` includes the revision, effective policy, modules, edges, diagnostics
and violation chains. `--check` prints the report and exits unsuccessfully
if a boundary is violated or analysis is incomplete. You can combine the
two flags. Invalid policies and missing root files are errors in either mode.

## What counts as a dependency?

**Rust:** Izanami follows `mod` declarations from the crate root, including
inline modules, `name.rs` and `name/mod.rs`. Declaring a child alone doesn't
create an edge. `use` and `pub use` trees, including groups, aliases and
wildcards, resolve to the deepest declared module on the path. Bare imports
must name a local child. Qualified references starting with `crate`, `self`
or `super` also count. Izanami doesn't expand macros or follow type aliases.

**Go:** Izanami reads imports, including grouped, aliased, blank and dot
imports. Only packages found inside the same module count. Nested modules,
external packages and vendored dependencies are outside that graph.

Both languages use the [source exclusions](analysis.md#reading-the-measurements)
for tests and generated code. Build constraints are not evaluated. A path
can combine imports from different builds; check those conditions before
changing code. Parse failures, unsupported Rust `#[path]` overrides,
ambiguous module definitions and selectors matching no modules are reported
as incomplete. Inspect `graphs` and `diagnostics` before relying on a clean
result.
