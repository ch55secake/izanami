use super::{Context, Fixture, Options, Run, Snapshot, Status};
use serde::Serialize;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Serialize)]
pub(super) struct Report<'a> {
    id: Option<i64>,
    revision: &'a str,
    baseline_id: Option<i64>,
    baseline_revision: Option<&'a str>,
    max_byte_growth: Option<u64>,
    max_duration_growth_ms: Option<u64>,
    matrix: Vec<Row<'a>>,
    gaps: Vec<&'static str>,
    pub incomplete: bool,
    pub regressions: usize,
    uncertainty: &'static str,
}

#[derive(Serialize)]
struct Row<'a> {
    #[serde(flatten)]
    context: Context<'a>,
    baseline_status: Option<Status>,
    status: Status,
    binary_bytes: BTreeMap<&'a str, Change>,
    test_duration_ms: Change,
    tests: Vec<Timing<'a>>,
    fixtures: BTreeMap<&'a str, Replay<'a>>,
    gaps: Vec<String>,
    reviews: Vec<Review>,
}

#[derive(Serialize)]
struct Change {
    baseline: Option<u64>,
    current: Option<u64>,
    delta: Option<i128>,
    percent: Option<f64>,
}

impl Change {
    fn new(baseline: Option<u64>, current: Option<u64>) -> Self {
        let delta = baseline
            .zip(current)
            .map(|(a, b)| i128::from(b) - i128::from(a));
        let percent = delta
            .zip(baseline)
            .and_then(|(diff, base)| (base != 0).then(|| diff as f64 * 100.0 / base as f64));
        Self {
            baseline,
            current,
            delta,
            percent,
        }
    }

    fn check(&self, label: &str, unit: &str, limit: Option<u64>, reviews: &mut Vec<Review>) {
        if let (Some(delta), Some(limit)) = (self.delta, limit)
            && delta > i128::from(limit)
        {
            reviews.push(Review {
                kind: "growth",
                evidence: format!("{label} increased by {delta} {unit} (limit {limit})."),
                suggestion: if unit == "bytes" {
                    "Compare build flags, linked dependencies and the largest changed sections."
                } else {
                    "Repeat the suite on a matched runner and inspect the largest per-test increases."
                },
                acceptance: format!("Confirm {label} grows by at most {limit} {unit} under the same conditions."),
            });
        }
    }

    fn print(&self, name: &str, unit: &str) {
        print!("  {name}: ");
        if let Some(current) = self.current {
            print!("{current} {unit}");
        } else {
            print!("missing");
        }
        if let Some(base) = self.baseline {
            print!("  baseline {base} {unit}");
        }
        if let Some(delta) = self.delta {
            print!("  {delta:+} {unit}");
        }
        if let Some(percent) = self.percent {
            print!(" ({percent:+.2}%)");
        }
        println!();
    }
}

#[derive(Serialize)]
struct Timing<'a> {
    name: &'a str,
    duration_ms: Change,
}

#[derive(Serialize)]
struct Replay<'a> {
    baseline: Option<&'a Fixture>,
    current: Option<&'a Fixture>,
    result: ReplayResult,
}

#[derive(Serialize)]
#[serde(rename_all = "kebab-case")]
enum ReplayResult {
    NoBaseline,
    Missing,
    DifferentInput,
    Matched,
    Changed,
}

impl ReplayResult {
    fn label(&self) -> &'static str {
        match self {
            Self::NoBaseline => "no baseline",
            Self::Missing => "missing",
            Self::DifferentInput => "different input",
            Self::Matched => "matched",
            Self::Changed => "changed",
        }
    }
}

impl<'a> Replay<'a> {
    fn compare(baseline: Option<&'a Fixture>, current: Option<&'a Fixture>) -> Self {
        let result = match (baseline, current) {
            (None, _) => ReplayResult::NoBaseline,
            (_, None) => ReplayResult::Missing,
            (Some(a), Some(b)) if a.input_sha256 != b.input_sha256 => ReplayResult::DifferentInput,
            (Some(a), Some(b)) if a.output_sha256 == b.output_sha256 => ReplayResult::Matched,
            _ => ReplayResult::Changed,
        };
        Self {
            baseline,
            current,
            result,
        }
    }
}

#[derive(Serialize)]
struct Review {
    kind: &'static str,
    evidence: String,
    suggestion: &'static str,
    acceptance: String,
}

fn names<'a, T>(
    before: &'a BTreeMap<String, T>,
    after: &'a BTreeMap<String, T>,
) -> BTreeSet<&'a str> {
    before
        .keys()
        .chain(after.keys())
        .map(String::as_str)
        .collect()
}

impl<'a> Row<'a> {
    fn compare(context: Context<'a>, old: &'a Run, new: &'a Run, options: &Options) -> Self {
        let mut reviews = Vec::new();
        let mut gaps = Vec::new();
        if old.status == Status::Passed && new.status == Status::Failed {
            reviews.push(Review {
                kind: "compatibility",
                evidence: "This configuration passed at the baseline and now fails.".into(),
                suggestion: "Inspect the first failing CI step and reproduce it on this platform and toolchain.",
                acceptance: "The same configuration passes again.".into(),
            });
        } else if old.status == Status::Passed && new.status != Status::Passed {
            gaps.push(format!("Previously passing run is {}", new.status.name()));
        }

        let mut binary_bytes = BTreeMap::new();
        for name in names(&old.binary_bytes, &new.binary_bytes) {
            let change = Change::new(
                old.binary_bytes.get(name).copied(),
                new.binary_bytes.get(name).copied(),
            );
            if new.status == Status::Passed && change.current.is_none() {
                gaps.push(format!("Missing binary {name:?}"));
            }
            change.check(name, "bytes", options.max_byte_growth, &mut reviews);
            binary_bytes.insert(name, change);
        }
        let test_duration_ms = Change::new(old.test_duration_ms, new.test_duration_ms);
        if new.status == Status::Passed
            && test_duration_ms.baseline.is_some()
            && test_duration_ms.current.is_none()
        {
            gaps.push("Missing test suite duration".into());
        }
        test_duration_ms.check(
            "Test suite",
            "ms",
            options.max_duration_growth_ms,
            &mut reviews,
        );

        let mut tests = Vec::new();
        for name in names(&old.tests_ms, &new.tests_ms) {
            let duration_ms = Change::new(
                old.tests_ms.get(name).copied(),
                new.tests_ms.get(name).copied(),
            );
            if new.status == Status::Passed && duration_ms.current.is_none() {
                gaps.push(format!("Missing timing for {name:?}"));
            }
            tests.push(Timing { name, duration_ms });
        }
        tests.sort_unstable_by_key(|t| (Reverse(t.duration_ms.current), t.name));

        let mut fixtures = BTreeMap::new();
        for name in names(&old.fixtures, &new.fixtures) {
            let replay = Replay::compare(old.fixtures.get(name), new.fixtures.get(name));
            match replay.result {
                ReplayResult::Changed => reviews.push(Review {
                    kind: "behaviour",
                    evidence: format!("Fixture {name:?} produced a different output for the same input."),
                    suggestion: "Compare the captured outputs and check the intended behaviour and normalization.",
                    acceptance: format!("Replay {name:?} with matching output or document the intentional change."),
                }),
                ReplayResult::Missing | ReplayResult::DifferentInput if new.status == Status::Passed => {
                    gaps.push(format!("Fixture {name:?}: {}", replay.result.label()));
                }
                _ => {}
            }
            fixtures.insert(name, replay);
        }
        Self {
            context,
            baseline_status: options.baseline.as_ref().map(|_| old.status),
            status: new.status,
            binary_bytes,
            test_duration_ms,
            tests,
            fixtures,
            gaps,
            reviews,
        }
    }

    fn print(&self) {
        let Context {
            platform,
            toolchain,
            profile,
        } = self.context;
        print!("\n{platform} / {toolchain} / {profile}: ");
        if let Some(status) = self.baseline_status {
            print!("{} -> ", status.name());
        }
        println!("{}", self.status.name());
        for (name, change) in &self.binary_bytes {
            change.print(name, "bytes");
        }
        if self.test_duration_ms.current.is_some() || self.test_duration_ms.baseline.is_some() {
            self.test_duration_ms.print("Test suite", "ms");
        }
        for test in self
            .tests
            .iter()
            .filter(|t| t.duration_ms.current.is_some())
            .take(5)
        {
            test.duration_ms.print(test.name, "ms");
        }
        for (name, fixture) in &self.fixtures {
            println!("  Replay {name:?}: {}", fixture.result.label());
        }
        for gap in &self.gaps {
            println!("  Incomplete: {gap}");
        }
        for review in &self.reviews {
            println!(
                "  Review ({}): {}\n  {}\n  Acceptance: {}",
                review.kind, review.evidence, review.suggestion, review.acceptance
            );
        }
    }
}

impl<'a> Report<'a> {
    pub fn compare(
        id: Option<i64>,
        current: &'a Snapshot,
        baseline_id: Option<i64>,
        baseline: Option<&'a Snapshot>,
        options: &Options,
    ) -> Self {
        let mut pairs: BTreeMap<_, (&Run, &Run)> = BTreeMap::new();
        if let Some(baseline) = baseline {
            for run in &baseline.runs {
                pairs.insert(run.context(), (run, &MISSING_RUN));
            }
        }
        for run in &current.runs {
            pairs
                .entry(run.context())
                .or_insert((&MISSING_RUN, &MISSING_RUN))
                .1 = run;
        }
        let matrix: Vec<_> = pairs
            .into_iter()
            .map(|(context, (old, new))| Row::compare(context, old, new, options))
            .collect();
        let mut gaps = Vec::new();
        if baseline.is_some()
            && !matrix
                .iter()
                .any(|r| r.baseline_status == Some(Status::Passed))
        {
            gaps.push("No passing baseline configuration");
        }
        if options.max_byte_growth.is_some()
            && !matrix
                .iter()
                .flat_map(|r| r.binary_bytes.values())
                .any(|c| c.delta.is_some())
        {
            gaps.push("No comparable binary sizes for the requested limit");
        }
        if options.max_duration_growth_ms.is_some()
            && !matrix.iter().any(|r| r.test_duration_ms.delta.is_some())
        {
            gaps.push("No comparable suite durations for the requested limit");
        }
        Self {
            id,
            revision: &current.revision,
            baseline_id,
            baseline_revision: baseline.map(|s| s.revision.as_str()),
            max_byte_growth: options.max_byte_growth,
            max_duration_growth_ms: options.max_duration_growth_ms,
            incomplete: !gaps.is_empty() || matrix.iter().any(|r| !r.gaps.is_empty()),
            gaps,
            regressions: matrix.iter().map(|r| r.reviews.len()).sum(),
            matrix,
            uncertainty: "CI labels and digests come from the producer. Runner load, build settings and intentional output changes can affect comparisons.",
        }
    }

    pub fn print(&self) {
        println!("Revision {}", self.revision);
        if let Some(id) = self.id {
            println!("CI report @{id}");
        }
        if let Some(revision) = self.baseline_revision {
            println!("Baseline {revision}");
        }
        for row in &self.matrix {
            row.print();
        }
        for gap in &self.gaps {
            println!("Incomplete: {gap}");
        }
        println!(
            "\nRegressions to review: {}\n{}",
            self.regressions, self.uncertainty
        );
    }
}

static MISSING_RUN: std::sync::LazyLock<Run> = std::sync::LazyLock::new(Run::default);
