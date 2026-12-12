mod go;
mod rust;

use crate::Result;
use crate::repository::{self, Blobs};
use crate::source::{self, Language};
use clap::Args;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::PathBuf;
use tree_sitter::{Parser, Tree};

const POLICY: &str = ".izanami/architecture.json";

#[derive(Args)]
pub struct Options {
    repository: String,
    /// Local policy file instead of .izanami/architecture.json at HEAD
    #[arg(long)]
    rules: Option<PathBuf>,
    /// Exit unsuccessfully on violations or incomplete analysis
    #[arg(long)]
    check: bool,
    #[arg(long)]
    json: bool,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Policy {
    deny: Vec<Rule>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Rule {
    name: String,
    root: String,
    from: String,
    to: String,
    #[serde(default)]
    transitive: bool,
}

#[derive(Clone, Eq, Ord, PartialEq, PartialOrd, Serialize)]
struct Edge {
    from: String,
    to: String,
    path: String,
    line: usize,
    reference: String,
}

#[derive(Default, Serialize)]
struct Graph {
    modules: BTreeSet<String>,
    edges: Vec<Edge>,
    diagnostics: BTreeSet<String>,
}

#[derive(Serialize)]
struct Violation {
    rule: String,
    root: String,
    chain: Vec<Edge>,
    confidence: &'static str,
    suggestion: &'static str,
    acceptance: String,
    uncertainty: &'static str,
}

#[derive(Serialize)]
struct Report {
    revision: String,
    policy: Policy,
    partial: bool,
    graphs: BTreeMap<String, Graph>,
    violations: Vec<Violation>,
}

struct Snapshot {
    files: BTreeMap<String, String>,
    blobs: Blobs,
    parser: Parser,
}

impl Snapshot {
    fn read(&mut self, path: &str) -> Result<Vec<u8>> {
        let id = self
            .files
            .get(path)
            .ok_or_else(|| format!("Missing committed file: {path}"))?;
        Ok(self.blobs.read(id)?)
    }

    fn parse(
        &mut self,
        path: &str,
        language: Language,
        graph: &mut Graph,
    ) -> Result<Option<(String, Tree)>> {
        if let Ok(source) = String::from_utf8(self.read(path)?) {
            if source::generated(&source) {
                return Ok(None);
            }
            if let Some(tree) = source::syntax(&mut self.parser, language, &source) {
                return Ok(Some((source, tree)));
            }
        }
        graph
            .diagnostics
            .insert(format!("{path}: could not parse source"));
        Ok(None)
    }

    fn graph(&mut self, root: &str) -> Result<Graph> {
        let mut graph = if root == "go.mod" || root.ends_with("/go.mod") {
            go::graph(self, root)?
        } else if Language::for_path(root) == Some(Language::Rust) {
            rust::graph(self, root)?
        } else {
            return Err(format!("Expected a Rust crate root or go.mod: {root}").into());
        };
        // Retain one stable source witness per directed module pair.
        graph.edges.sort_unstable();
        graph
            .edges
            .dedup_by(|a, b| a.from == b.from && a.to == b.to);
        Ok(graph)
    }
}

fn matches_module(selector: &str, module: &str, separator: &str) -> bool {
    let Some(prefix) = selector
        .strip_suffix("**")
        .and_then(|p| p.strip_suffix(separator))
    else {
        return selector == module;
    };
    prefix == module
        || module
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with(separator))
}

impl Graph {
    fn check(&mut self, rule: &Rule, violations: &mut Vec<Violation>) {
        let separator = if rule.root.ends_with(".rs") {
            "::"
        } else {
            "/"
        };
        let select = |pattern: &str| {
            self.modules
                .iter()
                .filter(|m| matches_module(pattern, m, separator))
                .map(String::as_str)
                .collect::<BTreeSet<_>>()
        };
        let starts = select(&rule.from);
        let targets = select(&rule.to);
        for (pattern, matches) in [(&rule.from, &starts), (&rule.to, &targets)] {
            if matches.is_empty() {
                self.diagnostics
                    .insert(format!("{}: no modules match {pattern:?}", rule.name));
            }
        }
        let mut outgoing = BTreeMap::<_, Vec<_>>::new();
        for edge in &self.edges {
            outgoing.entry(edge.from.as_str()).or_default().push(edge);
        }
        for start in starts {
            if !targets.is_empty() {
                rule.trace(start, &targets, &outgoing, violations);
            }
        }
    }
}

impl Rule {
    fn trace(
        &self,
        start: &str,
        targets: &BTreeSet<&str>,
        outgoing: &BTreeMap<&str, Vec<&Edge>>,
        violations: &mut Vec<Violation>,
    ) {
        // Breadth first, in sorted module order: cycles terminate and ties
        // choose the same shortest path regardless of source order.
        let mut queue = VecDeque::from([start]);
        let mut previous = BTreeMap::<&str, &Edge>::new();
        while let Some(module) = queue.pop_front() {
            let Some(edges) = outgoing.get(module) else {
                continue;
            };
            for &edge in edges {
                let next = edge.to.as_str();
                if next == start || previous.contains_key(next) {
                    continue;
                }
                previous.insert(next, edge);
                if self.transitive {
                    queue.push_back(next);
                }
                if !targets.contains(next) {
                    continue;
                }
                let mut chain = Vec::new();
                let mut current = next;
                while current != start {
                    let step = previous[current];
                    chain.push(step.clone());
                    current = &step.from;
                }
                chain.reverse();
                let scope = if self.transitive {
                    "direct or indirect"
                } else {
                    "direct"
                };
                violations.push(Violation {
                    rule: self.name.clone(),
                    root: self.root.clone(),
                    confidence: if chain.len() == 1 { "high" } else { "medium" },
                    suggestion: "Move the dependency behind an allowed boundary or pass the required behaviour into the caller.",
                    acceptance: format!("Rerun the check: no {scope} dependency from {start} to {next}."),
                    uncertainty: "Source references do not establish runtime calls. Conditional imports may belong to different builds.",
                    chain,
                });
            }
        }
    }
}

fn analyze(options: &Options) -> Result<Report> {
    let (root, _) = repository::root_paths(&options.repository)?;
    let revision = repository::revision(&root)?;
    let files = repository::files(&root, &revision)?
        .into_iter()
        .filter_map(|f| Some((String::from_utf8(f.path).ok()?, f.id)))
        .collect();
    let mut snapshot = Snapshot {
        files,
        blobs: Blobs::open(&root)?,
        parser: Parser::new(),
    };
    let input = match &options.rules {
        Some(path) => std::fs::read(path)?,
        None => snapshot.read(POLICY)?,
    };
    let policy: Policy = serde_json::from_slice(&input)?;
    if policy.deny.is_empty() {
        return Err("Supply at least one architecture rule in deny".into());
    }
    let mut names = BTreeSet::new();
    let mut graphs = BTreeMap::new();
    let mut violations = Vec::new();
    for rule in &policy.deny {
        if [&rule.name, &rule.from, &rule.to]
            .iter()
            .any(|v| v.trim().is_empty())
            || !names.insert(&rule.name)
            || rule.from == rule.to
        {
            return Err(format!(
                "Expected a unique name and distinct, non-empty endpoints: {:?}",
                rule.name
            )
            .into());
        }
        let graph = match graphs.entry(rule.root.clone()) {
            std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::btree_map::Entry::Vacant(e) => e.insert(snapshot.graph(&rule.root)?),
        };
        graph.check(rule, &mut violations);
    }
    Ok(Report {
        revision,
        policy,
        partial: graphs.values().any(|g| !g.diagnostics.is_empty()),
        graphs,
        violations,
    })
}

pub fn run(options: Options) -> Result<()> {
    let report = analyze(&options)?;
    if options.json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        println!("Revision {}", report.revision);
        for (root, graph) in &report.graphs {
            println!(
                "{root}  modules: {}, edges: {}",
                graph.modules.len(),
                graph.edges.len()
            );
            for warning in &graph.diagnostics {
                println!("  Incomplete: {warning}");
            }
        }
        println!(
            "Rules: {}, violations: {}",
            report.policy.deny.len(),
            report.violations.len()
        );
        for v in &report.violations {
            println!("\n{} ({}, {} confidence)", v.rule, v.root, v.confidence);
            for edge in &v.chain {
                println!(
                    "  {} -> {}  {:?}:{}  {}",
                    edge.from, edge.to, edge.path, edge.line, edge.reference
                );
            }
            println!(
                "{}\nAcceptance: {}\nUncertainty: {}",
                v.suggestion, v.acceptance, v.uncertainty
            );
        }
    }
    if options.check && (!report.violations.is_empty() || report.partial) {
        return Err("Architecture violations or incomplete analysis; see report".into());
    }
    Ok(())
}
