use crate::Result;
use crate::repository::{self, Blobs};
use clap::{Args, ValueEnum};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

#[derive(Args)]
pub struct Options {
    repository: String,
    /// Captured tool output, not a command
    report: PathBuf,
    #[arg(long, value_enum)]
    tool: Tool,
    /// Full commit ID recorded when the report was produced
    #[arg(long)]
    revision: String,
    /// Target context (required for Cargo backlog reviews)
    #[arg(long)]
    target: Option<String>,
    /// Cargo features (required for backlog reviews), e.g. default, all or a list
    #[arg(long, value_delimiter = ',')]
    features: Vec<String>,
    /// Repository-relative go.mod for a Go report
    #[arg(long)]
    manifest: Option<String>,
    /// Save eligible reviews to the local backlog
    #[arg(long)]
    save: bool,
    /// Retire absent reviews for this tool and context (full reports only)
    #[arg(long, requires = "save")]
    complete: bool,
    #[arg(long)]
    json: bool,
}

#[derive(Clone, Copy, ValueEnum, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Tool {
    CargoMachete,
    CargoUdeps,
    GoModTidy,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Context {
    pub tool: Tool,
    pub target: Option<String>,
    pub features: BTreeSet<String>,
    manifest: Option<String>,
}

#[derive(Serialize, Deserialize)]
pub struct Dependency {
    pub path: String,
    pub start: usize,
    pub name: String,
    pub package: String,
    pub kind: String,
    pub context: Context,
    #[serde(flatten)]
    assessment: Assessment,
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum Assessment {
    Observation {
        excluded: String,
    },
    Review {
        priority: String,
        confidence: String,
        reason: String,
        suggestion: String,
        acceptance: String,
        uncertainty: String,
    },
}

#[derive(Serialize)]
pub struct Import {
    pub revision: String,
    pub context: Context,
    pub complete: bool,
    pub observations: Vec<Dependency>,
}

impl Dependency {
    pub fn priority(&self) -> Option<&str> {
        match &self.assessment {
            Assessment::Observation { .. } => None,
            Assessment::Review { priority, .. } => Some(priority),
        }
    }

    pub fn print_review(&self) {
        match &self.assessment {
            Assessment::Observation { excluded } => println!("  Observation only: {excluded}"),
            Assessment::Review {
                confidence,
                reason,
                suggestion,
                acceptance,
                uncertainty,
                ..
            } => {
                println!(
                    "{confidence} confidence. {reason}\n{suggestion}\nAcceptance: {acceptance}\nUncertainty: {uncertainty}"
                );
            }
        }
    }
}

impl Import {
    pub fn reviews(&self) -> impl Iterator<Item = &Dependency> {
        self.observations.iter().filter(|d| d.priority().is_some())
    }
}

impl Context {
    pub fn label(&self) -> String {
        let tool = self.tool.to_possible_value().unwrap();
        let features = self.features.iter().cloned().collect::<Vec<_>>().join(",");
        let target = self.target.as_deref().unwrap_or("unspecified");
        let mut label = format!("{}; target: {target}", tool.get_name());
        if !matches!(self.tool, Tool::GoModTidy) {
            label.push_str(&format!(
                "; features: {}",
                if features.is_empty() {
                    "unspecified"
                } else {
                    &features
                }
            ));
        }
        label
    }
}

// Resolve report paths lexically. Only Git supplies the manifest bytes.
fn manifest_path(root: &str, path: &str, expected: &str) -> Result<String> {
    let path = Path::new(path);
    let path = path.strip_prefix(root).unwrap_or(path);
    if path
        .components()
        .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
    {
        return Err(format!("Manifest outside repository: {path:?}").into());
    }
    let path: PathBuf = path
        .components()
        .filter(|c| *c != Component::CurDir)
        .collect();
    if path.file_name() != Some(expected.as_ref()) {
        return Err(format!("Expected a {expected} path").into());
    }
    path.into_os_string()
        .into_string()
        .map_err(|_| "Invalid manifest path".into())
}

pub fn run(options: Options) -> Result<()> {
    let (root, _) = repository::root_paths(&options.repository)?;
    let revision = repository::revision(&root)?;
    if options.revision != revision {
        return Err(format!("Report revision must match the full HEAD commit {revision}").into());
    }
    let manifest = match options.tool {
        Tool::GoModTidy if !options.features.is_empty() => {
            return Err("--features requires a Cargo report".into());
        }
        Tool::GoModTidy => Some(manifest_path(
            &root,
            options.manifest.as_deref().unwrap_or("go.mod"),
            "go.mod",
        )?),
        _ if options.manifest.is_some() => {
            return Err("--manifest is for go-mod-tidy reports".into());
        }
        _ => None,
    };
    if options
        .target
        .iter()
        .chain(&options.features)
        .any(|s| s.trim().is_empty() || s.trim() != s)
    {
        return Err(
            "Expected non-empty target and feature names without surrounding whitespace".into(),
        );
    }
    let context = Context {
        tool: options.tool,
        target: options.target,
        features: options.features.into_iter().collect(),
        manifest,
    };
    let input = std::fs::read_to_string(&options.report)?;
    let observations = analyze(&root, &revision, &context, &input)?;
    let report = Import {
        revision,
        context,
        complete: options.complete,
        observations,
    };
    if options.save {
        crate::backlog::open()?.import(&root, &report)?;
    }
    if options.json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        println!("{}  {}", report.revision, report.context.label());
        for dep in &report.observations {
            println!(
                "{}  {:?}:{}  {} ({})",
                dep.package, dep.path, dep.start, dep.name, dep.kind
            );
            dep.print_review();
        }
        println!(
            "{} eligible for review{}",
            report.reviews().count(),
            if options.save { " (saved)" } else { "" }
        );
    }
    Ok(())
}

fn analyze(root: &str, revision: &str, context: &Context, input: &str) -> Result<Vec<Dependency>> {
    let files = repository::files(root, revision)?;
    let mut blobs = Blobs::open(root)?;
    let mut read = |path: &str| -> Result<String> {
        let file = files
            .iter()
            .find(|f| f.path == path.as_bytes())
            .ok_or_else(|| format!("Missing committed manifest: {path}"))?;
        Ok(String::from_utf8(blobs.read(&file.id)?)?)
    };
    let mut observations = Vec::new();
    if let Some(path) = &context.manifest {
        for decl in go_removals(&read(path)?, input)? {
            observations.push(decl.review(path, context));
        }
    } else {
        for package in cargo_reports(context.tool, input)? {
            let path = manifest_path(root, &package.manifest_path, "Cargo.toml")?;
            for decl in cargo_declarations(&read(&path)?, package)? {
                observations.push(decl.review(&path, context));
            }
        }
    }
    observations.sort_by(|a, b| (&a.path, a.start, &a.name).cmp(&(&b.path, b.start, &b.name)));
    observations.dedup_by(|a, b| a.path == b.path && a.start == b.start && a.name == b.name);
    Ok(observations)
}

struct Package {
    manifest_path: String,
    package_name: Option<String>,
    unused: Vec<(Vec<String>, Option<&'static str>)>,
}

fn cargo_reports(tool: Tool, input: &str) -> Result<Vec<Package>> {
    #[derive(Deserialize)]
    struct Machete {
        crates: Vec<MacheteCrate>,
    }
    #[derive(Deserialize)]
    struct MacheteCrate {
        manifest_path: String,
        package_name: String,
        unused: Vec<String>,
        #[serde(default)]
        unused_build: Vec<String>,
    }
    #[derive(Deserialize)]
    struct Udeps {
        success: bool,
        unused_deps: BTreeMap<String, UdepsCrate>,
    }
    #[derive(Deserialize)]
    struct UdepsCrate {
        manifest_path: String,
        normal: Vec<String>,
        development: Vec<String>,
        build: Vec<String>,
    }
    match tool {
        Tool::CargoMachete => {
            let value: serde_json::Value = serde_json::from_str(input)?;
            if value == serde_json::json!({}) {
                return Ok(vec![]);
            }
            Ok(serde_json::from_value::<Machete>(value)?
                .crates
                .into_iter()
                .map(|p| Package {
                    manifest_path: p.manifest_path,
                    package_name: Some(p.package_name),
                    unused: vec![
                        (p.unused, None),
                        (p.unused_build, Some("build-dependencies")),
                    ],
                })
                .collect())
        }
        Tool::CargoUdeps => {
            let report: Udeps = serde_json::from_str(input)?;
            if report.success
                != report
                    .unused_deps
                    .values()
                    .all(|p| p.normal.is_empty() && p.development.is_empty() && p.build.is_empty())
            {
                return Err("Inconsistent cargo-udeps report".into());
            }
            Ok(report
                .unused_deps
                .into_values()
                .map(|p| Package {
                    manifest_path: p.manifest_path,
                    package_name: None,
                    unused: vec![
                        (p.normal, Some("dependencies")),
                        (p.development, Some("dev-dependencies")),
                        (p.build, Some("build-dependencies")),
                    ],
                })
                .collect())
        }
        Tool::GoModTidy => unreachable!(),
    }
}

struct Declaration {
    name: String,
    package: String,
    kind: String,
    line: usize,
    excluded: Option<String>,
}

impl Declaration {
    fn review(mut self, path: &str, context: &Context) -> Dependency {
        let go = matches!(context.tool, Tool::GoModTidy);
        if !go
            && (context.target.is_none() || context.features.is_empty())
            && self.excluded.is_none()
        {
            self.excluded = Some("Missing Cargo target or feature context.".into());
        }
        let assessment = match self.excluded {
            Some(excluded) => Assessment::Observation { excluded },
            None => Assessment::Review {
                priority: "low".into(),
                confidence: if go { "medium" } else { "low" }.into(),
                reason: if go { "The tidy diff removes this module requirement." }
                    else { "The supplied tool report marks this declared dependency unused." }.into(),
                suggestion: "Check consumers and supported build configurations before removing the declaration.".into(),
                acceptance: "Build and test supported configurations; rerun the dependency check.".into(),
                uncertainty: "This report covers only the supplied context. Generated code and other build configurations may still depend on it.".into(),
            },
        };
        Dependency {
            path: path.into(),
            start: self.line,
            name: self.name,
            package: self.package,
            kind: self.kind,
            context: context.clone(),
            assessment,
        }
    }
}

fn cargo_declarations(text: &str, package: Package) -> Result<Vec<Declaration>> {
    let doc = toml_edit::Document::parse(text)?;
    let root = doc.as_table();
    let crate_name = root
        .get("package")
        .and_then(|p| p.get("name"))
        .and_then(|n| n.as_str())
        .ok_or("Cargo report requires a package manifest")?;
    if package
        .package_name
        .as_ref()
        .is_some_and(|p| p != crate_name)
    {
        return Err(format!("Report package does not match {crate_name}").into());
    }
    let feature_deps = feature_dependencies(root);
    let mut tables = vec![(None, root)];
    if let Some(targets) = root.get("target").and_then(|i| i.as_table()) {
        tables.extend(
            targets
                .iter()
                .filter_map(|(name, item)| Some((Some(name), item.as_table()?))),
        );
    }
    let mut declarations = Vec::new();
    for (names, requested) in package.unused {
        for name in names {
            let mut matches = Vec::new();
            for &(target, table) in &tables {
                matches.extend(cargo_matches(
                    text,
                    crate_name,
                    table,
                    target,
                    &name,
                    feature_deps.contains(name.as_str()),
                )?);
            }
            // Even a tool that specifies the dependency kind may not distinguish
            // multiple targets or overlapping runtime and development uses.
            let ambiguous = matches.len() > 1;
            matches.retain(|d| requested.is_none_or(|k| k == d.kind));
            if matches.is_empty() {
                return Err(format!(
                    "No matching declaration for {name} in {}",
                    package.manifest_path
                )
                .into());
            }
            for mut item in matches {
                if ambiguous {
                    item.excluded = Some("Dependency appears in multiple tables.".into());
                }
                declarations.push(item);
            }
        }
    }
    Ok(declarations)
}

fn feature_dependencies(root: &toml_edit::Table) -> BTreeSet<&str> {
    let Some(features) = root.get("features").and_then(|i| i.as_table_like()) else {
        return BTreeSet::new();
    };
    features
        .iter()
        .filter_map(|(_, v)| v.as_array())
        .flat_map(|a| a.iter())
        .filter_map(|v| v.as_str())
        .map(|feature| {
            let dep = feature.strip_prefix("dep:").unwrap_or(feature);
            dep.split('/').next().unwrap().trim_end_matches('?')
        })
        .collect()
}

fn cargo_matches(
    text: &str,
    package: &str,
    table: &toml_edit::Table,
    target: Option<&str>,
    name: &str,
    feature: bool,
) -> Result<Vec<Declaration>> {
    let mut matches = Vec::new();
    for kind in ["dependencies", "dev-dependencies", "build-dependencies"] {
        let Some(deps) = table.get(kind).and_then(|i| i.as_table_like()) else {
            continue;
        };
        let Some((key, value)) = deps.get_key_value(name) else {
            continue;
        };
        let offset = key.span().ok_or("Missing Cargo dependency location")?.start;
        let line = text.as_bytes()[..offset]
            .iter()
            .filter(|&&b| b == b'\n')
            .count()
            + 1;
        let excluded = if let Some(target) = target {
            Some(format!("Only declared for {target}."))
        } else if kind != "dependencies" {
            Some("Build or development dependency.".into())
        } else if value.get("workspace").and_then(|i| i.as_bool()) == Some(true) {
            Some("Inherited from the workspace.".into())
        } else if feature || value.get("optional").and_then(|i| i.as_bool()) == Some(true) {
            Some("Optional or referenced by a Cargo feature.".into())
        } else {
            None
        };
        matches.push(Declaration {
            name: name.into(),
            package: package.into(),
            kind: kind.into(),
            line,
            excluded,
        });
    }
    Ok(matches)
}

fn go_removals(text: &str, input: &str) -> Result<Vec<Declaration>> {
    let (package, original) = requirements(text)?;
    if input.is_empty() {
        return Ok(vec![]);
    }
    let mut proposed = None;
    let mut sum = false;
    for part in input.split("\ndiff ") {
        let part = part.strip_prefix("diff ").unwrap_or(part);
        let (header, body) = part.split_once('\n').ok_or("Missing tidy diff header")?;
        let body = format!("{}\n", body.trim_end_matches('\n'));
        let patch = diffy::Patch::from_str(&body)?;
        if patch.hunks().is_empty() {
            return Err("Empty tidy diff section".into());
        }
        match (header, patch.original(), patch.modified()) {
            ("current/go.mod tidy/go.mod", Some("current/go.mod"), Some("tidy/go.mod"))
                if proposed.is_none() && !sum =>
            {
                proposed = Some(diffy::apply(text, &patch)?);
            }
            ("current/go.sum tidy/go.sum", Some("current/go.sum"), Some("tidy/go.sum")) if !sum => {
                sum = true
            }
            _ => return Err("Expected a go mod tidy -diff report".into()),
        }
    }
    let Some(proposed) = proposed else {
        return Ok(vec![]);
    };
    // Compare module identities, not removed lines: tidy also moves requirements
    // between blocks, updates versions and marks some requirements indirect.
    let (new_package, remaining) = requirements(&proposed)?;
    if package != new_package {
        return Err("Go module identity changed in diff".into());
    }
    Ok(original
        .into_iter()
        .filter(|(name, _)| !remaining.contains_key(name))
        .map(|(name, (line, indirect))| Declaration {
            name: name.into(),
            line,
            package: package.into(),
            kind: "require".into(),
            excluded: indirect.then(|| "Indirect Go requirement.".into()),
        })
        .collect())
}

type Requirements<'a> = BTreeMap<&'a str, (usize, bool)>;

fn requirements(text: &str) -> Result<(&str, Requirements<'_>)> {
    use gomod_rs::Directive;
    let mut module = None;
    let mut requirements = BTreeMap::new();
    let lines: Vec<_> = text.lines().collect();
    let directives = gomod_rs::parse_gomod(text).map_err(|e| format!("Invalid go.mod: {e:?}"))?;
    // gomod-rs can return a valid prefix when it encounters an unknown directive.
    let end = directives.last().ok_or("Empty go.mod")?.range.1.offset;
    if text[end..]
        .lines()
        .any(|line| !line.trim().is_empty() && !line.trim_start().starts_with("//"))
    {
        return Err("Unsupported or incomplete go.mod directive".into());
    }
    for item in directives {
        match item.value {
            Directive::Module { module_path } => {
                if module.replace(module_path).is_some() {
                    return Err("Duplicate Go module declaration".into());
                }
            }
            Directive::Require { specs } => {
                for spec in specs {
                    let line = spec.range.0.line as usize;
                    let indirect = lines[line - 1]
                        .split_once("//")
                        .is_some_and(|(_, c)| c.trim().starts_with("indirect"));
                    if requirements
                        .insert(spec.value.0, (line, indirect))
                        .is_some()
                    {
                        return Err("Duplicate Go requirement".into());
                    }
                }
            }
            _ => {}
        }
    }
    Ok((module.ok_or("Missing Go module name")?, requirements))
}
