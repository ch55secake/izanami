use crate::Result;
use crate::report::function_changes;
use crate::repository::{self, Blobs, git};
use crate::source::{self, Language};
use blake3::{Hash, Hasher};
use serde::Serialize;
use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap, HashSet};
use tree_sitter::{Node, Parser};

const MIN_TOKENS: usize = 60;
const MAX_EDITED_FILES: usize = 20;

struct Body {
    exact: Hash,
    normalized: Hash,
    tokens: usize,
}

// Only abstract simple bindings. In particular, keep API names, member
// accesses, types, constants and operators as evidence against a match.
fn body(node: Node, source: &str, language: Language) -> Option<Body> {
    let block = node.child_by_field_name("body")?;
    let mut bindings = HashMap::new();
    let mut bind = |id: Node| {
        let name = &source[id.byte_range()];
        if id.kind() == "identifier" && name != "_" {
            let next = bindings.len();
            bindings.entry(name).or_insert(next);
        }
    };
    for field in ["receiver", "parameters"] {
        if let Some(list) = node.child_by_field_name(field) {
            for param in list.named_children(&mut list.walk()) {
                if let Some(pattern) = param.child_by_field_name("pattern") {
                    bind(pattern);
                }
                for id in param.children_by_field_name("name", &mut param.walk()) {
                    bind(id);
                }
            }
        }
    }
    let mut exact = Hasher::new();
    exact.update(match language {
        Language::Rust => b"rust",
        Language::Go => b"go",
    });
    let mut normalized = exact.clone();
    let mut tokens = 0;
    let nested = source::walk_function(block, |n, _| {
        let kind = n.kind_id().to_le_bytes();
        exact.update(&kind);
        normalized.update(&kind);
        if n.child_count() > 0 {
            return 0;
        }
        tokens += 1;
        let text = &source[n.byte_range()];
        let length = (text.len() as u64).to_le_bytes();
        exact.update(&length).update(text.as_bytes());
        if n.kind() == "identifier" {
            let parent = n.parent().unwrap();
            let declaration = match parent.kind() {
                "let_declaration" => parent.child_by_field_name("pattern") == Some(n),
                "var_spec" => parent
                    .children_by_field_name("name", &mut parent.walk())
                    .any(|id| id == n),
                "expression_list" => parent.parent().is_some_and(|p| {
                    matches!(p.kind(), "short_var_declaration" | "range_clause")
                        && p.child_by_field_name("left") == Some(parent)
                }),
                _ => false,
            };
            if declaration && text != "_" {
                let next = bindings.len();
                bindings.entry(text).or_insert(next);
            }
            if let Some(index) = bindings.get(text)
                && !matches!(parent.kind(), "scoped_identifier" | "macro_invocation")
                && parent.child_by_field_name("function") != Some(n)
            {
                normalized
                    .update(&[1])
                    .update(&(*index as u64).to_le_bytes());
                return 0;
            }
        }
        normalized
            .update(&[0])
            .update(&length)
            .update(text.as_bytes());
        0
    });
    // The shared walker excludes named inner functions. Never label the
    // containing body exact when part of it was excluded.
    (!nested && tokens >= MIN_TOKENS).then(|| Body {
        exact: exact.finalize(),
        normalized: normalized.finalize(),
        tokens,
    })
}

#[derive(Ord, PartialOrd, Eq, PartialEq, Serialize)]
struct Location {
    repository: String,
    revision: String,
    path: String,
    name: String,
    start: usize,
    end: usize,
    variant: usize,
}

struct Variant {
    normalized: Option<Hash>,
    tokens: usize,
    locations: Vec<Location>,
}

#[derive(Serialize)]
struct Coupling {
    repository: String,
    copies: usize,
    any_changed: usize,
    all_changed: Vec<String>,
    shared_days: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    review: Option<Review>,
}

#[derive(Serialize)]
struct Review {
    suggestion: &'static str,
    acceptance: &'static str,
}

#[derive(Serialize)]
struct Group {
    kind: &'static str,
    tokens: usize,
    locations: Vec<Location>,
    coupling: Vec<Coupling>,
}

impl Group {
    fn support(&self) -> usize {
        self.coupling
            .iter()
            .filter(|c| c.review.is_some())
            .map(|c| c.shared_days)
            .max()
            .unwrap_or(0)
    }
}

#[derive(Serialize)]
struct Snapshot {
    repository: String,
    revision: String,
    shallow: bool,
    skipped_files: Vec<String>,
    skipped_versions: usize,
}

#[derive(Serialize)]
struct Comparison {
    window_days: u32,
    uncertainty: &'static str,
    repositories: Vec<Snapshot>,
    groups: Vec<Group>,
}

fn collect(snapshot: &mut Snapshot, index: &mut HashMap<Hash, Variant>) -> Result<()> {
    let mut parser = Parser::new();
    let mut blobs = Blobs::open(&snapshot.repository)?;
    for file in repository::files(&snapshot.repository, &snapshot.revision)? {
        let Ok(path) = str::from_utf8(&file.path) else {
            snapshot
                .skipped_files
                .push(String::from_utf8_lossy(&file.path).into_owned());
            continue;
        };
        let Some(language) = Language::for_path(path) else {
            continue;
        };
        let bytes = blobs.read(&file.id)?;
        let parsed = source::functions(&mut parser, language, &bytes, |node, name, text| {
            let Some(body) = body(node, text, language) else {
                return;
            };
            let location = Location {
                repository: snapshot.repository.clone(),
                revision: snapshot.revision.clone(),
                path: path.to_string(),
                name,
                start: node.start_position().row + 1,
                end: node.end_position().row + 1,
                variant: 0,
            };
            // Identical bodies can have different parameter declarations.
            // Keep them together, but avoid inferring renames in that case.
            let variant = index.entry(body.exact).or_insert_with(|| Variant {
                normalized: Some(body.normalized),
                tokens: body.tokens,
                locations: vec![],
            });
            if variant.normalized != Some(body.normalized) {
                variant.normalized = None;
            }
            variant.locations.push(location);
        });
        if parsed.is_none() {
            snapshot.skipped_files.push(path.into());
        }
    }
    Ok(())
}

fn group_variants(index: HashMap<Hash, Variant>) -> Vec<Group> {
    let mut families: HashMap<Hash, Vec<Variant>> = HashMap::new();
    for (exact, variant) in index {
        families
            .entry(variant.normalized.unwrap_or(exact))
            .or_default()
            .push(variant);
    }
    let mut groups = Vec::new();
    for mut variants in families.into_values() {
        if variants.len() == 1 && variants[0].locations.len() == 1 {
            continue;
        }
        variants.sort_by(|a, b| a.locations[0].cmp(&b.locations[0]));
        let mut group = Group {
            kind: if variants.len() == 1 {
                "exact"
            } else {
                "candidate"
            },
            tokens: variants[0].tokens,
            locations: Vec::new(),
            coupling: vec![],
        };
        for (i, variant) in variants.into_iter().enumerate() {
            for mut location in variant.locations {
                location.variant = i + 1;
                group.locations.push(location);
            }
        }
        groups.push(group);
    }
    groups
}

// Count the intersection and union of function edits, not file touches.
// Index by path so each relevant historical blob is parsed once per file.
fn couple(snapshot: &mut Snapshot, groups: &mut [Group]) -> Result<()> {
    let mut files: BTreeMap<String, Vec<(usize, String)>> = BTreeMap::new();
    let mut copies = vec![0; groups.len()];
    for (i, group) in groups.iter().enumerate() {
        let local: Vec<_> = group
            .locations
            .iter()
            .filter(|l| l.repository == snapshot.repository)
            .collect();
        if local.len() < 2 {
            continue;
        }
        copies[i] = local.len();
        for location in local {
            files
                .entry(location.path.clone())
                .or_default()
                .push((i, location.name.clone()));
        }
    }
    if files.is_empty() {
        return Ok(());
    }
    let history = repository::history(&snapshot.repository, &snapshot.revision)?;
    let mut breadth = HashMap::new();
    for edit in history.values().flatten() {
        *breadth.entry(&edit.commit).or_insert(0) += 1;
    }
    let mut counts = vec![BTreeMap::new(); groups.len()];
    let mut parser = Parser::new();
    let mut blobs = Blobs::open(&snapshot.repository)?;
    for (path, subjects) in files {
        let Some(edits) = history.get(path.as_bytes()) else {
            continue;
        };
        let names: Vec<_> = subjects.iter().map(|(_, name)| name.as_str()).collect();
        let changes = function_changes(
            Language::for_path(&path).unwrap(),
            &names,
            edits,
            &mut parser,
            &mut blobs,
            &mut snapshot.skipped_versions,
        )?;
        for ((i, _), changed) in subjects.iter().zip(changes) {
            for edit in changed
                .into_iter()
                .filter(|e| breadth[&e.commit] <= MAX_EDITED_FILES)
            {
                *counts[*i].entry((&edit.commit, edit.day)).or_insert(0) += 1;
            }
        }
    }
    for (i, counts) in counts.into_iter().enumerate() {
        if copies[i] < 2 {
            continue;
        }
        let mut days = HashSet::new();
        let mut shared = vec![];
        for (&(commit, day), &count) in &counts {
            if count == copies[i] {
                days.insert(day);
                shared.push(commit.clone());
            }
        }
        let repeated = shared.len() >= 3 && days.len() >= 2 && shared.len() * 2 >= counts.len();
        groups[i].coupling.push(Coupling {
            repository: snapshot.repository.clone(),
            copies: copies[i],
            any_changed: counts.len(),
            all_changed: shared,
            shared_days: days.len(),
            review: repeated.then_some(Review {
                suggestion: "Compare the joint edits. If the copies share one contract, consider extracting that behaviour.",
                acceptance: "Exercise each caller with equivalent inputs and preserve any intentional differences.",
            }),
        });
    }
    Ok(())
}

pub fn run(paths: &[String], json: bool) -> Result<()> {
    let mut roots = BTreeMap::new();
    for path in paths {
        let (root, common) = repository::root_paths(path)?;
        if roots.entry(common).or_insert_with(|| root.clone()) != &root {
            return Err("Select just one worktree per Git repository".into());
        }
    }
    let mut index = HashMap::new();
    let mut repositories = Vec::new();
    for root in roots.into_values() {
        let mut snapshot = Snapshot {
            revision: repository::revision(&root)?,
            shallow: git(&root, &["rev-parse", "--is-shallow-repository"])? == b"true\n",
            repository: root,
            skipped_files: vec![],
            skipped_versions: 0,
        };
        collect(&mut snapshot, &mut index)?;
        repositories.push(snapshot);
    }

    let mut groups = group_variants(index);
    for snapshot in &mut repositories {
        couple(snapshot, &mut groups)?;
    }
    groups.sort_by(|a, b| {
        let key =
            |g: &Group| Reverse((g.support(), g.kind == "exact", g.tokens, g.locations.len()));
        key(a)
            .cmp(&key(b))
            .then_with(|| a.locations.cmp(&b.locations))
    });
    let report = Comparison {
        window_days: 90,
        uncertainty: "Matching syntax does not establish equivalent behaviour. Compare inputs, callers and tests before sharing code.",
        repositories,
        groups,
    };
    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        report.print();
    }
    Ok(())
}

impl Comparison {
    fn print(&self) {
        for snapshot in &self.repositories {
            println!("{} @ {}", snapshot.repository, snapshot.revision);
            if snapshot.shallow
                || !snapshot.skipped_files.is_empty()
                || snapshot.skipped_versions > 0
            {
                println!(
                    "  Incomplete: shallow={}, {} skipped files, {} skipped versions",
                    snapshot.shallow,
                    snapshot.skipped_files.len(),
                    snapshot.skipped_versions
                );
            }
        }
        println!(
            "{} matching groups ({} days of edit history)",
            self.groups.len(),
            self.window_days
        );
        for group in &self.groups {
            println!("\n[{}] {} body tokens", group.kind, group.tokens);
            for l in &group.locations {
                println!(
                    "  v{}  {}  {:?}:{}-{}",
                    l.variant,
                    l.name,
                    format!("{}/{}", l.repository, l.path),
                    l.start,
                    l.end
                );
            }
            for c in &group.coupling {
                if c.any_changed == 0 {
                    println!("  {}: no qualifying edits observed", c.repository);
                    continue;
                }
                println!(
                    "  {}: {} of {} commits edited all {} copies together ({} days)",
                    c.repository,
                    c.all_changed.len(),
                    c.any_changed,
                    c.copies,
                    c.shared_days
                );
                if let Some(review) = &c.review {
                    println!(
                        "  {}\n  Acceptance: {}",
                        review.suggestion, review.acceptance
                    );
                }
            }
        }
        if !self.groups.is_empty() {
            println!("\nSame variant = exact body tokens. {}", self.uncertainty);
        }
    }
}
