use crate::repository::{self, Blobs, Edit, git};
use crate::source::{self, Function, Language};
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::io;
use tree_sitter::Parser;

const MIN_COMPLEXITY: usize = 30;
const MIN_EDITS: usize = 6;
const MIN_DAYS: usize = 3;

#[derive(Serialize)]
pub struct Report {
    pub revision: String,
    pub skipped_files: Vec<String>,
    #[serde(flatten)]
    pub results: Results,
}

#[derive(Serialize)]
#[serde(untagged)]
pub enum Results {
    Complexity {
        functions: Vec<Measurement>,
    },
    Findings {
        window_days: u32,
        shallow: bool,
        skipped_versions: usize,
        findings: Vec<Finding>,
    },
}

#[derive(Deserialize, Serialize)]
pub struct Measurement {
    pub path: String,
    #[serde(flatten)]
    pub function: Function,
}

#[derive(Deserialize, Serialize)]
pub struct Finding {
    #[serde(flatten)]
    pub subject: Measurement,
    pub priority: String,
    pub confidence: String,
    pub commits: Vec<String>,
    pub active_days: usize,
    pub reason: String,
    pub suggestion: String,
    pub acceptance: String,
    pub uncertainty: String,
}

impl Finding {
    pub fn rank(&self) -> Reverse<(bool, usize, usize, usize)> {
        Reverse((
            self.priority == "high",
            self.active_days,
            self.commits.len(),
            self.subject.function.metrics.cognitive,
        ))
    }
}

fn active_days(edits: &[Edit]) -> usize {
    edits.iter().map(|e| e.day).collect::<HashSet<_>>().len()
}

pub fn function_changes<'a>(
    language: Language,
    names: &[&str],
    edits: &'a [Edit],
    parser: &mut Parser,
    blobs: &mut Blobs,
    skipped: &mut usize,
) -> io::Result<Vec<Vec<&'a Edit>>> {
    // Keep only the candidate hashes, and only for this file. Consecutive
    // changes often share a blob even when the file has hundreds of revisions.
    let mut versions = HashMap::new();
    for id in edits.iter().flat_map(|e| [&e.before, &e.after]) {
        if versions.contains_key(id) {
            continue;
        }
        let hashes = source::fingerprints(parser, language, &blobs.read(id)?, names)
            .unwrap_or_else(|| {
                *skipped += 1;
                vec![None; names.len()]
            });
        versions.insert(id, hashes);
    }
    let mut changes = Vec::new();
    for (column, _) in names.iter().enumerate() {
        let changed: Vec<_> = edits
            .iter()
            .take_while(|edit| versions[&edit.before][column].is_some())
            .filter(|edit| {
                matches!((versions[&edit.before][column], versions[&edit.after][column]),
                     (Some(a), Some(b)) if a != b)
            })
            .collect();
        changes.push(changed);
    }
    Ok(changes)
}

fn review_file(
    path: &str,
    language: Language,
    functions: Vec<Function>,
    edits: &[Edit],
    parser: &mut Parser,
    blobs: &mut Blobs,
    skipped: &mut usize,
) -> io::Result<Vec<Finding>> {
    let mut counts = HashMap::new();
    for f in &functions {
        *counts.entry(f.name.clone()).or_insert(0) += 1;
    }
    let candidates: Vec<_> = functions
        .into_iter()
        .filter(|f| {
            f.metrics.cognitive >= MIN_COMPLEXITY && f.metrics.nesting >= 3 && counts[&f.name] == 1
        })
        .collect();
    if candidates.is_empty() {
        return Ok(vec![]);
    }
    let names: Vec<_> = candidates.iter().map(|f| f.name.as_str()).collect();
    let changes = function_changes(language, &names, edits, parser, blobs, skipped)?;
    let mut findings = Vec::new();
    for (function, changed) in candidates.into_iter().zip(changes) {
        let days = changed.iter().map(|e| e.day).collect::<HashSet<_>>().len();
        if changed.len() < MIN_EDITS || days < MIN_DAYS {
            continue;
        }
        let high = days >= 4 && changed.len() >= 8 && function.metrics.cognitive >= 50;
        let scope = function.metrics.scope.as_ref().unwrap();
        let region = format!("{} at lines {}–{}", scope.kind, scope.start, scope.end);
        let suggestion = if scope.kind == "control flow" {
            format!(
                "Trace the enclosing decisions around the {region} before changing this function."
            )
        } else {
            format!("Consider extracting the {region} into a named helper.")
        };
        findings.push(Finding {
            subject: Measurement { path: path.into(), function },
            priority: if high { "high" } else { "medium" }.into(),
            confidence: "medium".into(),
            commits: changed.iter().map(|e| e.commit.clone()).collect(),
            active_days: days,
            reason: "Repeated edits require navigating complex control flow.".into(),
            suggestion,
            acceptance: "Cover the targeted paths with tests, preserve their behaviour and reduce nesting in the caller.".into(),
            uncertainty: "History applies to the whole function, not necessarily the suggested lines. Moves and name reuse can distort counts.".into(),
        });
    }
    Ok(findings)
}

pub fn scan(repo: &str, revision: &str, findings: bool) -> io::Result<Report> {
    let mut blobs = Blobs::open(repo)?;
    let mut parser = Parser::new();
    let mut skipped_files = vec![];
    let history = if findings {
        repository::history(repo, revision)?
    } else {
        HashMap::new()
    };
    let mut results = if findings {
        Results::Findings {
            window_days: 90,
            shallow: git(repo, &["rev-parse", "--is-shallow-repository"])? == b"true\n",
            skipped_versions: 0,
            findings: vec![],
        }
    } else {
        Results::Complexity { functions: vec![] }
    };
    for file in repository::files(repo, revision)? {
        let path = String::from_utf8_lossy(&file.path);
        let Some(language) = Language::for_path(&path) else {
            continue;
        };
        let edits = history
            .get(&file.path)
            .map(Vec::as_slice)
            .unwrap_or_default();
        if findings && (edits.len() < MIN_EDITS || active_days(edits) < MIN_DAYS) {
            continue;
        }
        let Some(functions) = source::parse(&mut parser, language, &blobs.read(&file.id)?) else {
            skipped_files.push(path.into_owned());
            continue;
        };
        match &mut results {
            Results::Complexity { functions: rows } => {
                rows.extend(functions.into_iter().map(|function| Measurement {
                    path: path.to_string(),
                    function,
                }));
            }
            Results::Findings {
                skipped_versions,
                findings,
                ..
            } => {
                findings.extend(review_file(
                    &path,
                    language,
                    functions,
                    edits,
                    &mut parser,
                    &mut blobs,
                    skipped_versions,
                )?);
            }
        }
    }
    // Stable sort preserves Git tree and source order for ties.
    match &mut results {
        Results::Complexity { functions } => {
            functions.sort_by_key(|m| Reverse(m.function.metrics.cognitive))
        }
        Results::Findings { findings, .. } => findings.sort_by_key(Finding::rank),
    }
    Ok(Report {
        revision: revision.into(),
        skipped_files,
        results,
    })
}

impl Report {
    pub fn print(&self) {
        println!("Revision {}", self.revision);
        for path in &self.skipped_files {
            println!("Skipped (parse error): {path:?}");
        }
        match &self.results {
            Results::Complexity { functions } => {
                println!(" COG  CYC  DEPTH  BRANCHES  CODE  PARAMS  FUNCTION");
                for row in functions {
                    let f = &row.function;
                    let m = &f.metrics;
                    println!(
                        "{:4} {:4} {:6} {:9} {:5} {:7}  {}  {:?}:{}-{}",
                        m.cognitive,
                        m.cyclomatic,
                        m.nesting,
                        m.branches,
                        m.code_lines,
                        f.parameters,
                        f.name,
                        row.path,
                        f.start,
                        f.end
                    );
                }
            }
            Results::Findings {
                window_days,
                shallow,
                skipped_versions,
                findings,
            } => {
                println!(
                    "{} maintenance candidates ({window_days} days)",
                    findings.len()
                );
                if *shallow {
                    println!("Shallow repository: history is incomplete.");
                }
                if *skipped_versions > 0 {
                    println!("Skipped {skipped_versions} unparseable historical versions.");
                }
                for finding in findings.iter().take(5) {
                    let f = &finding.subject.function;
                    println!(
                        "\n[{} priority, {} confidence] Review {}  {:?}:{}-{}",
                        finding.priority,
                        finding.confidence,
                        f.name,
                        finding.subject.path,
                        f.start,
                        f.end
                    );
                    println!(
                        "  {} edits on {} days; cognitive {}, cyclomatic {}, depth {}.",
                        finding.commits.len(),
                        finding.active_days,
                        f.metrics.cognitive,
                        f.metrics.cyclomatic,
                        f.metrics.nesting
                    );
                    println!("  {}", finding.suggestion);
                }
                if let Some(first) = findings.first() {
                    println!("\nWhy: {}", first.reason);
                    println!("Acceptance: {}", first.acceptance);
                    println!("Uncertainty: {}", first.uncertainty);
                    println!("Use --json for all findings and supporting commit IDs.");
                }
            }
        }
    }
}
