# Check documentation drift

```sh
izanami docs /path/to/repo
izanami docs /path/to/repo --check --json
```

Izanami checks local Markdown links and images at one Git revision. If the
repository also contains `.izanami/help.json`, it compares CLI examples with
that snapshot of the command's help. It never runs examples, invokes a
project's CLI, fetches URLs or writes to the backlog.

Each finding gives the path, line, evidence, expected behaviour, a suggested
edit and an acceptance criterion. The report includes the commit ID and
counts of the documents, references and examples checked. `--check` prints
the report and exits unsuccessfully if there are findings or unreadable
paths or documents. Without a fixture, the report says **Links only**.

## Check local references

Links resolve relative to the referring `.md` or `.markdown` file. A leading
`/` starts at the repository root. Directories, percent-encoded names and
references like `[guide][manual]` are supported. For a shared definition,
the report points to the line defining `[manual]: ...` once. Markdown
fragments are checked against GitHub-style heading IDs, including duplicate
headings, and simple explicit anchors such as `<a name="setup"></a>`.

External URLs, paths outside the repository and destinations inside symlinks
or submodules are skipped. Fragments on non-Markdown files are not checked.
Sites with generated routes or custom heading IDs may need manual review.

## Check CLI examples

Commit a JSON fixture at `.izanami/help.json` alongside the docs. This
example describes `tool scan`, which replaced `--output` with `--format`:

```json
{
  "version": 1,
  "commands": {
    "tool": {
      "flags": ["-h", "--help"],
      "options": ["--config"],
      "subcommands": {
        "scan": {
          "flags": ["-h", "--help", "--json"],
          "options": ["--format"],
          "renamed": { "--output": "--format" }
        }
      }
    }
  }
}
```

With this fixture, `tool scan --output json` produces a `renamed-flag`
finding: **Replace --output with --format.** Without an explicit rename the
report lists the accepted names instead of guessing a replacement.

- `version` identifies the fixture format. Git versions the help snapshot
  together with the documentation. See [Izanami's fixture](../.izanami/help.json).
- List every accepted spelling at each level, including aliases and inherited
  options. `flags` take no value; `options` consume one value, either as the
  next word or after `=`. `renamed` maps obsolete names to current ones.
- When `subcommands` is nonempty, the first non-option word selects a child.
  Other commands accept positional arguments. The check stops at `--` or the
  first mismatch. It doesn't check required arguments, values or combinations.

To **require** a fixture in CI, pass its repository-relative path explicitly:

```sh
izanami docs /path/to/repo --fixture .izanami/help.json --check
```

A missing required fixture, an invalid rename or an unsupported format is an
error. The fixture and Markdown always come from `HEAD`, even with `--fixture`.

Izanami checks inline code in prose and fences labelled `sh`, `bash`, `zsh`,
`shell` or `console` when a line starts with a configured program name.
It recognises a `$ ` prompt, quoted arguments, comments and lines continued
with a space and backslash. Pipelines, substitutions and compound commands
are outside this static subset. To document an intentionally obsolete or
invalid example, add `ignore` after the language:

````md
```sh ignore
tool scan --output json
```
````
