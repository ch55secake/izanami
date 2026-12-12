mod analysis;
mod architecture;
mod backlog;
mod dashboard;
mod dependencies;
mod docs;
mod duplicates;
mod regressions;
mod report;
mod repository;
mod source;
mod states;

use clap::{Parser, Subcommand};
use repository::git;
use std::collections::HashMap;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn rank<'a>(tree: &'a [u8], history: &[u8]) -> Vec<(&'a [u8], usize)> {
    let mut counts: HashMap<_, _> = tree
        .split(|&b| b == 0)
        .filter(|path| !path.is_empty())
        .map(|path| (path, 0))
        .collect();
    for path in history.split(|&b| b == 0) {
        if let Some(count) = counts.get_mut(path) {
            *count += 1;
        }
    }
    let mut rows: Vec<_> = counts.into_iter().filter(|(_, n)| *n > 0).collect();
    rows.sort_unstable_by_key(|&(path, n)| (std::cmp::Reverse(n), path));
    rows
}

#[derive(Parser)]
#[command(about = "Evidence-backed maintenance tasks across local Git repositories")]
enum Command {
    /// Most frequently changed files
    Hotspots { repository: String },
    /// Check local Rust and Go module boundaries against explicit rules
    Architecture(architecture::Options),
    /// Review an existing Cargo or Go unused-dependency report
    Dependencies(dependencies::Options),
    /// Check local Markdown links and CLI examples against committed help
    Docs(docs::Options),
    /// Inspect guarded writes to Rust and Go state fields
    States(states::Options),
    /// Compare Rust and Go implementations across one or more Git roots
    Duplicates {
        #[arg(required = true)]
        repositories: Vec<String>,
        #[arg(long)]
        json: bool,
    },
    /// Measure Rust and Go functions without saving a scan
    Complexity {
        repository: String,
        #[arg(long)]
        json: bool,
    },
    /// Read the saved backlog, or run a one-off report for a path
    Findings {
        repository: Option<String>,
        #[arg(long)]
        json: bool,
        /// Include dismissed candidates in the saved backlog
        #[arg(long, conflicts_with = "repository")]
        all: bool,
    },
    /// Manage explicitly selected local repositories
    #[command(subcommand)]
    Repo(Repo),
    /// Compare captured CI measurements, or list saved CI history
    Regressions(regressions::Options),
    /// Review the saved maintenance backlog in a local browser
    Dashboard {
        /// Loopback port (0 selects an available port)
        #[arg(long, default_value_t = 7331)]
        port: u16,
    },
    /// Register and scan a Git root, or refresh all registered repositories
    Scan {
        repository: Option<String>,
        /// Bypass the SQLite analysis cache for this scan
        #[arg(long)]
        no_cache: bool,
    },
    /// Inspect evidence and previous occurrences
    Show {
        id: i64,
        #[arg(long)]
        json: bool,
    },
    /// Hide a finding across scans
    Dismiss {
        id: i64,
        #[arg(long)]
        reason: String,
    },
    /// Remove a dismissal
    Reopen { id: i64 },
}

#[derive(Subcommand)]
enum Repo {
    /// Register a Git working tree
    Add { repository: String },
    /// Stop tracking a repository by catalogue ID, preserving its history
    Remove { id: i64 },
    /// List registered roots and their latest scans
    List,
}

fn main() -> Result<()> {
    match Command::parse() {
        Command::Hotspots { repository } => hotspots(&repository),
        Command::Architecture(options) => architecture::run(options),
        Command::Dependencies(options) => dependencies::run(options),
        Command::Docs(options) => docs::run(options),
        Command::States(options) => states::run(options),
        Command::Duplicates { repositories, json } => duplicates::run(&repositories, json),
        Command::Complexity { repository, json } => one_off(&repository, false, json),
        Command::Findings {
            repository: Some(path),
            json,
            ..
        } => one_off(&path, true, json),
        Command::Findings {
            repository: None,
            json,
            all,
        } => backlog::open()?.list(all, json),
        Command::Repo(Repo::Add { repository }) => {
            let repo = backlog::open()?.register(&repository)?;
            println!("Registered {}", repo.root);
            Ok(())
        }
        Command::Repo(Repo::List) => backlog::open()?.repositories(),
        Command::Repo(Repo::Remove { id }) => backlog::open()?.remove(id),
        Command::Regressions(options) => regressions::run(options),
        Command::Dashboard { port } => dashboard::serve(port),
        Command::Scan {
            repository,
            no_cache,
        } => backlog::open()?.scan(repository.as_deref(), !no_cache),
        Command::Show { id, json } => backlog::open()?.show(id, json),
        Command::Dismiss { id, reason } => backlog::open()?.review(id, Some(reason.trim())),
        Command::Reopen { id } => backlog::open()?.review(id, None),
    }
}

fn one_off(repo: &str, findings: bool, json: bool) -> Result<()> {
    let mut analysis = analysis::Analysis::open(repo, None)?;
    let report = report::scan(&mut analysis, &repository::revision(repo)?, findings)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        report.print();
    }
    Ok(())
}

fn hotspots(repo: &str) -> Result<()> {
    let revision = repository::revision(repo)?;
    let tree = git(
        repo,
        &["ls-tree", "-rz", "--full-tree", "--name-only", &revision],
    )?;
    let history = git(
        repo,
        &[
            "log",
            "--since-as-filter=90 days ago",
            "--no-merges",
            "--no-renames",
            "--format=",
            "--name-only",
            "-z",
            &revision,
        ],
    )?;
    println!("COMMITS  PATH (90 days)");
    for (path, count) in rank(&tree, &history).into_iter().take(10) {
        println!("{count:7}  {:?}", String::from_utf8_lossy(path));
    }
    Ok(())
}

#[test]
fn ignores_deleted_paths_and_breaks_ties_by_path() {
    let rows = rank(
        b"b\0a\0two words\0old\0",
        b"b\0gone\0two words\0a\0two words\0",
    );
    assert_eq!(rows, vec![(&b"two words"[..], 2), (b"a", 1), (b"b", 1)]);
}
