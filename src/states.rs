mod extract;

use crate::Result;
use crate::repository::{self, Blobs};
use crate::source::{self, Language};
use clap::Args;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use tree_sitter::Parser;

const POLICY: &str = ".izanami/states.json";

#[derive(Args)]
pub struct Options {
    repository: String,
    /// Use a local policy instead of the committed .izanami/states.json
    #[arg(long)]
    rules: Option<PathBuf>,
    /// Require a policy and fail on violations or incomplete evidence
    #[arg(long)]
    check: bool,
    #[arg(long)]
    json: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Policy {
    machines: Vec<Rule>,
}

#[derive(Serialize, Eq, Ord, PartialEq, PartialOrd)]
struct Field {
    path: String,
    owner: String,
    field: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rule {
    path: String,
    owner: String,
    field: String,
    #[serde(rename = "type")]
    ty: String,
    transitions: Vec<Allowed>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Allowed {
    from: String,
    to: Vec<String>,
}

#[derive(Serialize)]
struct Machine {
    #[serde(flatten)]
    field: Field,
    #[serde(rename = "type")]
    ty: String,
    line: usize,
    states: BTreeMap<String, usize>,
    writes: Vec<Write>,
}

#[derive(Serialize)]
struct Write {
    method: String,
    line: usize,
    guard_line: Option<usize>,
    from: Option<String>,
    to: Option<String>,
}

#[derive(Serialize)]
struct Violation {
    path: String,
    line: usize,
    evidence: String,
    suggestion: &'static str,
    acceptance: &'static str,
}

#[derive(Default, Serialize)]
struct Report {
    revision: String,
    configured: bool,
    machines: Vec<Machine>,
    diagnostics: Vec<String>,
    violations: Vec<Violation>,
    uncertainty: &'static str,
}

impl Rule {
    fn validate(&self) -> Result<()> {
        let states: BTreeSet<_> = self.transitions.iter().map(|t| &t.from).collect();
        if [&self.path, &self.owner, &self.field, &self.ty]
            .iter()
            .any(|s| s.trim().is_empty())
            || states.is_empty()
            || states.len() != self.transitions.len()
            || states.iter().any(|s| s.trim().is_empty())
        {
            return Err("Expected a named field, type and unique source states".into());
        }
        for transition in &self.transitions {
            let mut seen = BTreeSet::new();
            for target in &transition.to {
                if !states.contains(target) || !seen.insert(target) {
                    return Err(format!(
                        "Unknown or repeated target {target:?} from {:?}",
                        transition.from
                    )
                    .into());
                }
            }
        }
        Ok(())
    }
}

impl Report {
    fn compare(&mut self, machine: &Machine, rule: &Rule) {
        let Field { path, owner, field } = &machine.field;
        let subject = format!("{owner}.{field}");
        let mut violation = |line, evidence, suggestion| {
            self.violations.push(Violation {
                path: path.clone(),
                line,
                evidence,
                suggestion,
                acceptance: "Field type, state names and guarded writes match the reviewed policy.",
            });
        };
        if machine.ty != rule.ty {
            violation(
                machine.line,
                format!("{subject} uses {}, expected {}", machine.ty, rule.ty),
                "Restore the intended field type or review the policy for the new type.",
            );
            return;
        }
        let allowed: BTreeMap<_, _> = rule.transitions.iter().map(|t| (&t.from, &t.to)).collect();
        for (state, &line) in &machine.states {
            if !allowed.contains_key(state) {
                violation(
                    line,
                    format!("{subject}: {state} is absent from the policy"),
                    "Specify the allowed destinations for this state, including an empty list for a terminal state.",
                );
            }
        }
        for state in allowed.keys() {
            if !machine.states.contains_key(*state) {
                violation(
                    machine.line,
                    format!(
                        "{subject}: policy state {state} is not declared by {}",
                        rule.ty
                    ),
                    "Check for a removed or renamed state and update its references.",
                );
            }
        }
        for write in &machine.writes {
            if let (Some(from), Some(to)) = (&write.from, &write.to)
                && let Some(targets) = allowed.get(from)
                && allowed.contains_key(to)
                && !targets.contains(to)
            {
                violation(
                    write.line,
                    format!(
                        "{subject} in {}: {from} -> {to} is not allowed",
                        write.method
                    ),
                    "Correct the guard or destination, or explicitly allow the transition if intentional.",
                );
            }
        }
    }
}

fn analyze(options: &Options) -> Result<Report> {
    let (root, _) = repository::root_paths(&options.repository)?;
    let revision = repository::revision(&root)?;
    let files = repository::tree(&root, &revision)?;
    let mut blobs = Blobs::open(&root)?;
    let policy = if let Some(path) = &options.rules {
        Some(std::fs::read(path)?)
    } else if let Some(file) = files.iter().find(|f| f.path == POLICY.as_bytes()) {
        if !file.regular {
            return Err(format!("Expected a regular file at {POLICY}").into());
        }
        Some(blobs.read(&file.id)?)
    } else if options.check {
        return Err(format!("--check requires {POLICY} or --rules").into());
    } else {
        None
    };
    let mut report = Report {
        revision,
        configured: policy.is_some(),
        uncertainty: "Syntactic evidence in same-file receiver methods only. Guards do not prove runtime reachability; aliases, macros and indirect mutations are not resolved.",
        ..Report::default()
    };
    let mut rules = BTreeMap::new();
    let mut paths = BTreeSet::new();
    if let Some(bytes) = policy {
        let policy: Policy = serde_json::from_slice(&bytes)?;
        if policy.machines.is_empty() {
            return Err("Expected at least one state machine".into());
        }
        for rule in policy.machines {
            rule.validate()?;
            paths.insert(rule.path.clone());
            let field = Field {
                path: rule.path.clone(),
                owner: rule.owner.clone(),
                field: rule.field.clone(),
            };
            if rules.insert(field, rule).is_some() {
                return Err("Duplicate state machine field".into());
            }
        }
    }
    let mut parser = Parser::new();
    for file in files.into_iter().filter(|f| f.regular) {
        let Ok(path) = str::from_utf8(&file.path) else {
            continue;
        };
        if report.configured && !paths.contains(path) {
            continue;
        }
        let Some(language) = Language::for_path(path) else {
            continue;
        };
        let bytes = blobs.read(&file.id)?;
        let Ok(text) = str::from_utf8(&bytes) else {
            report.diagnostics.push(format!("{path}: invalid UTF-8"));
            continue;
        };
        if source::generated(text) {
            continue;
        }
        let Some(tree) = source::syntax(&mut parser, language, text) else {
            report
                .diagnostics
                .push(format!("{path}: could not parse source"));
            continue;
        };
        for machine in extract::machines(path, text, tree.root_node()) {
            if let Some(rule) = rules.remove(&machine.field) {
                report.compare(&machine, &rule);
            } else if report.configured
                || !machine
                    .writes
                    .iter()
                    .any(|w| w.from.is_some() && w.to.is_some())
            {
                // An enum field with only setters is not evidence of a state machine.
                continue;
            }
            let Field { owner, field, .. } = &machine.field;
            if machine.writes.is_empty() {
                report
                    .diagnostics
                    .push(format!("{path}: no direct writes to {owner}.{field}"));
            }
            let unknown = machine
                .writes
                .iter()
                .filter(|w| w.from.is_none() || w.to.is_none())
                .map(|w| w.line.to_string())
                .collect::<Vec<_>>();
            if !unknown.is_empty() {
                report.diagnostics.push(format!(
                    "{path}: unresolved writes to {owner}.{field} at lines {}",
                    unknown.join(", ")
                ));
            }
            report.machines.push(machine);
        }
    }
    for field in rules.keys() {
        report.diagnostics.push(format!(
            "{}: could not identify a unique local state type for {}.{}",
            field.path, field.owner, field.field
        ));
    }
    Ok(report)
}

pub fn run(options: Options) -> Result<()> {
    let report = analyze(&options)?;
    if options.json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        println!("Revision {}", report.revision);
        if !report.configured {
            println!("Discovery only; no state policy supplied.");
        }
        for machine in &report.machines {
            let Field { path, owner, field } = &machine.field;
            println!(
                "\n{path:?}:{}  {owner}.{field}: {}  ({})",
                machine.line,
                machine.ty,
                machine
                    .states
                    .keys()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            for write in &machine.writes {
                println!(
                    "  {} -> {}  {} at line {}{}",
                    write.from.as_deref().unwrap_or("?"),
                    write.to.as_deref().unwrap_or("?"),
                    write.method,
                    write.line,
                    write
                        .guard_line
                        .map_or_else(String::new, |line| format!(" (guard at line {line})"))
                );
            }
        }
        for d in &report.diagnostics {
            println!("Incomplete: {d}");
        }
        for v in &report.violations {
            println!(
                "{:?}:{}  {}\n  {}\n  Acceptance: {}",
                v.path, v.line, v.evidence, v.suggestion, v.acceptance
            );
        }
        println!(
            "State fields: {}. Violations: {}. {}",
            report.machines.len(),
            report.violations.len(),
            report.uncertainty
        );
    }
    if options.check && (!report.violations.is_empty() || !report.diagnostics.is_empty()) {
        return Err("State policy violations or incomplete analysis; see report".into());
    }
    Ok(())
}
