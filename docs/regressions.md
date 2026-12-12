# Compare CI runs

```sh
izanami regressions . current.json --baseline previous.json
```

Izanami reads two local reports and compares matching runs. It shows binary
sizes in bytes, test suite wall time in milliseconds and the five slowest
current tests per configuration. `--json` includes every test, both revisions,
the compatibility matrix, replay evidence and suggested reviews. Omit
`--baseline` to inspect a single report.

The reports come from your own CI. Izanami never downloads artifacts, builds
the project or runs its tests or fixtures. File-to-file comparisons need only
Git and the two JSON files.

## Capture a report

Use this version 1 format. Replace `revision` with the **full commit ID** of
the build. Each revision must exist in the selected local repository, but
neither needs to be checked out.

```json
{
  "version": 1,
  "revision": "74cb2a081e93a8078c886758511c3fa79c39081c",
  "runs": [
    {
      "platform": "ubuntu-24.04-x86_64",
      "toolchain": "rustc 1.100.1",
      "profile": "release-default",
      "status": "passed",
      "binary_bytes": { "cli": 6817792 },
      "test_duration_ms": 1800,
      "tests_ms": { "parser::roundtrip": 104, "cli::help": 12 }
    },
    {
      "platform": "macos-15-arm64",
      "toolchain": "rustc 1.100.1",
      "profile": "release-default",
      "status": "skipped"
    }
  ]
}
```

Use one row per **platform, toolchain and profile**. Include architecture,
compiler version, runner class, feature set, suite and relevant build flags
in these labels. Izanami matches them exactly. It checks commit identity but
cannot verify the producer's build settings.

- `status` is `passed`, `failed`, `skipped` or `missing`. Only passed runs
  can include measurements. An omitted configuration appears as `missing`
  when it exists on the other side of the comparison.
- All measurements are optional non-negative integers. Record uncompressed
  binary sizes under stable names. Report suite wall time separately from
  per-test timings: parallel test durations do not add up to wall time.
- Use unique binary, test and fixture names. Qualify tests by suite or
  package. Missing values have no delta; a zero baseline has an absolute
  delta but no percentage. Tests with equal durations sort by name.

To compare a fixture replay, add a `fixtures` object to a passed run on both
revisions. The producer hashes the input and the normalized output using
SHA-256, recording lowercase hexadecimal digests:

```json
{
  "fixtures": {
    "empty-list": {
      "input_sha256": "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
      "output_sha256": "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945"
    }
  }
}
```

Only a changed output for the **same input** prompts a review. If inputs
changed, capture the same case on both revisions before comparing outputs.
Keep raw outputs in CI so reviewers can inspect intentional changes.

## Decide what should fail CI

```sh
izanami regressions . current.json --baseline previous.json \
  --max-byte-growth 65536 --max-duration-growth-ms 500 --check --json
```

Growth is informational unless you specify a limit. The example allows
each binary to grow by 65,536 bytes and each matched suite by 500 ms. An
increase equal to the limit is allowed. Check timing changes on a comparable
runner before attributing them to code.

`--check` requires a baseline and exits unsuccessfully after printing the
report if either condition holds:

- **Regression:** a passing configuration fails, a growth limit is exceeded
  or a paired fixture output changes.
- **Incomplete comparison:** there is no passing baseline, a previously
  passing configuration is missing or skipped, a passed run loses a
  baseline measurement or comparable fixture, or a requested limit has
  no matching measurements.

An added configuration or a failure already present in the baseline is
visible in the matrix but is not a new regression. Inspect `incomplete`,
`gaps` and the per-configuration `reviews` separately in JSON.

## Keep history locally

```sh
izanami regressions . previous.json --save
izanami regressions . current.json --save
izanami regressions .
izanami regressions . @2 --baseline @1
```

`--save` registers the repository and saves only the selected report in
SQLite. Use the actual `@ID` values from the history listing. The list shows
the most recently imported snapshots first, not commit order. Reimporting
identical measurements in a different row order reuses the ID. Different
measurements at the same revision remain independently selectable.

Saved IDs are scoped to the registered repository. A comparison never
chooses a baseline implicitly. Saving historical evidence leaves the latest
source scan, backlog and review decisions intact.
