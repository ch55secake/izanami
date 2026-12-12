mod comparison;

use crate::{Result, backlog, repository};
use clap::Args;
use comparison::Report;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Args)]
pub struct Options {
    repository: String,
    /// Captured JSON file or @ID; omit to list saved reports
    report: Option<String>,
    /// Explicit baseline file or @ID from this repository
    #[arg(long, requires = "report")]
    baseline: Option<String>,
    /// Store the current report in local CI history
    #[arg(long, requires = "report")]
    save: bool,
    /// Allowed increase per binary, in bytes
    #[arg(long, requires = "baseline")]
    max_byte_growth: Option<u64>,
    /// Allowed increase in test suite wall time, in milliseconds
    #[arg(long, requires = "baseline")]
    max_duration_growth_ms: Option<u64>,
    /// Fail on regressions or incomplete baseline coverage
    #[arg(long, requires = "baseline")]
    check: bool,
    #[arg(long)]
    json: bool,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    version: u32,
    revision: String,
    runs: Vec<Run>,
}

#[derive(Clone, Copy, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Status {
    Passed,
    Failed,
    Skipped,
    #[default]
    Missing,
}

impl Status {
    fn name(self) -> &'static str {
        match self {
            Self::Passed => "passed",
            Self::Failed => "failed",
            Self::Skipped => "skipped",
            Self::Missing => "missing",
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Fixture {
    input_sha256: String,
    output_sha256: String,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Run {
    platform: String,
    toolchain: String,
    profile: String,
    status: Status,
    #[serde(default, deserialize_with = "unique_names")]
    binary_bytes: BTreeMap<String, u64>,
    test_duration_ms: Option<u64>,
    #[serde(default, deserialize_with = "unique_names")]
    tests_ms: BTreeMap<String, u64>,
    #[serde(default, deserialize_with = "unique_names")]
    fixtures: BTreeMap<String, Fixture>,
}

// Serde's default map decoder silently replaces earlier observations. A
// duplicated test, binary or replay name has no unambiguous baseline.
fn unique_names<'de, D, T>(decoder: D) -> std::result::Result<BTreeMap<String, T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    struct Names<T>(std::marker::PhantomData<T>);
    impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for Names<T> {
        type Value = BTreeMap<String, T>;

        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a map of uniquely named CI measurements")
        }

        fn visit_map<M: serde::de::MapAccess<'de>>(
            self,
            mut map: M,
        ) -> std::result::Result<Self::Value, M::Error> {
            let mut entries = BTreeMap::new();
            while let Some((name, value)) = map.next_entry()? {
                if entries.insert(name, value).is_some() {
                    return Err(serde::de::Error::custom("Duplicate CI measurement name"));
                }
            }
            Ok(entries)
        }
    }
    decoder.deserialize_map(Names(std::marker::PhantomData))
}

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd, Serialize)]
struct Context<'a> {
    platform: &'a str,
    toolchain: &'a str,
    profile: &'a str,
}

impl Run {
    fn context(&self) -> Context<'_> {
        Context {
            platform: &self.platform,
            toolchain: &self.toolchain,
            profile: &self.profile,
        }
    }

    fn validate(&self) -> Result<()> {
        let labels = [&self.platform, &self.toolchain, &self.profile]
            .into_iter()
            .chain(self.binary_bytes.keys())
            .chain(self.tests_ms.keys())
            .chain(self.fixtures.keys());
        for label in labels {
            if label.trim().is_empty() || label.trim() != label || label.contains(char::is_control)
            {
                return Err(format!("Invalid CI label: {label:?}").into());
            }
        }
        if self.status != Status::Passed
            && (!self.binary_bytes.is_empty()
                || self.test_duration_ms.is_some()
                || !self.tests_ms.is_empty()
                || !self.fixtures.is_empty())
        {
            return Err("Only passed runs can supply measurements or replay evidence".into());
        }
        for (name, fixture) in &self.fixtures {
            for digest in [&fixture.input_sha256, &fixture.output_sha256] {
                if digest.len() != 64 || !lower_hex(digest) {
                    return Err(format!("{name}: expected lowercase SHA-256 digests").into());
                }
            }
        }
        Ok(())
    }
}

fn lower_hex(value: &str) -> bool {
    value
        .bytes()
        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

impl Snapshot {
    fn parse(bytes: &[u8]) -> Result<Self> {
        let mut snapshot: Self = serde_json::from_slice(bytes)?;
        if snapshot.version != 1 || snapshot.runs.is_empty() {
            return Err("Expected CI report version 1 with at least one run".into());
        }
        for run in &snapshot.runs {
            run.validate()?;
        }
        snapshot
            .runs
            .sort_unstable_by(|a, b| a.context().cmp(&b.context()));
        if snapshot
            .runs
            .windows(2)
            .any(|runs| runs[0].context() == runs[1].context())
        {
            return Err("Duplicate platform, toolchain and profile in CI report".into());
        }
        Ok(snapshot)
    }

    fn load(root: &str, source: &str) -> Result<(Option<i64>, Self)> {
        if let Some(number) = source.strip_prefix('@') {
            let id = number.parse::<i64>()?;
            let mut saved = None;
            backlog::open()?.ci_history(root, Some(id), |_, payload| {
                saved = Some(Self::parse(payload.as_bytes())?);
                Ok(())
            })?;
            return Ok((
                Some(id),
                saved.ok_or_else(|| format!("Unknown CI report @{id} for {root}"))?,
            ));
        }
        let snapshot =
            Self::parse(&std::fs::read(source)?).map_err(|e| format!("{source}: {e}"))?;
        // Historical reports need not match HEAD. Require an exact local commit,
        // never an abbreviation, tag, revision expression or working-tree path.
        let revision = &snapshot.revision;
        if !matches!(revision.len(), 40 | 64)
            || !lower_hex(revision)
            || !repository::git(
                root,
                &["rev-parse", "--verify", &format!("{revision}^{{commit}}")],
            )
            .is_ok_and(|id| id == format!("{revision}\n").as_bytes())
        {
            return Err(
                format!("{source}: expected a full local Git commit ID, got {revision:?}").into(),
            );
        }
        Ok((None, snapshot))
    }
}

fn history(root: &str, json: bool) -> Result<()> {
    // Skip per-test timings and replay evidence when browsing large histories.
    #[derive(Deserialize)]
    struct Summary {
        revision: String,
        runs: Vec<RunSummary>,
    }
    #[derive(Deserialize, Serialize)]
    struct RunSummary {
        platform: String,
        toolchain: String,
        profile: String,
        status: Status,
        binary_bytes: BTreeMap<String, u64>,
        test_duration_ms: Option<u64>,
    }
    #[derive(Serialize)]
    struct Entry {
        id: i64,
        revision: String,
        #[serde(flatten)]
        run: RunSummary,
    }
    let mut entries = Vec::new();
    backlog::open()?.ci_history(root, None, |id, payload| {
        let snapshot: Summary = serde_json::from_str(payload)?;
        for run in snapshot.runs {
            entries.push(Entry {
                id,
                revision: snapshot.revision.clone(),
                run,
            });
        }
        Ok(())
    })?;
    if json {
        println!("{}", serde_json::to_string_pretty(&entries)?);
    } else {
        for Entry { id, revision, run } in entries {
            print!(
                "@{id}  {revision}  {} / {} / {}  {}",
                run.platform,
                run.toolchain,
                run.profile,
                run.status.name()
            );
            for (name, size) in run.binary_bytes {
                print!("  {name}: {size} bytes");
            }
            if let Some(ms) = run.test_duration_ms {
                print!("  tests: {ms} ms");
            }
            println!();
        }
    }
    Ok(())
}

pub fn run(options: Options) -> Result<()> {
    let (root, _) = repository::root_paths(&options.repository)?;
    let Some(source) = &options.report else {
        return history(&root, options.json);
    };
    let (mut id, current) = Snapshot::load(&root, source)?;
    let (baseline_id, baseline) = match &options.baseline {
        Some(source) => {
            let (id, snapshot) = Snapshot::load(&root, source)?;
            (id, Some(snapshot))
        }
        None => (None, None),
    };
    if options.save && id.is_none() {
        id = Some(backlog::open()?.save_ci(&root, &serde_json::to_string(&current)?)?);
    }
    let report = Report::compare(id, &current, baseline_id, baseline.as_ref(), &options);
    if options.json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        report.print();
    }
    if options.check && (report.incomplete || report.regressions > 0) {
        return Err("CI regressions or incomplete baseline coverage; see report".into());
    }
    Ok(())
}
