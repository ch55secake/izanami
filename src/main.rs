mod report;
mod repository;
mod source;

use repository::git;
use std::collections::HashMap;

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

const USAGE: &str = "Usage:
  izanami hotspots <repository>             Most frequently changed files
  izanami complexity <repository> [--json] Rust and Go function measurements
  izanami findings <repository> [--json]   Prioritised maintenance candidates";

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args == ["--help"] || args == ["-h"] {
        println!("{USAGE}");
        return Ok(());
    }
    let [command, repo, options @ ..] = args.as_slice() else {
        return Err(USAGE.into());
    };
    if !matches!(command.as_str(), "hotspots" | "complexity" | "findings")
        || !(options.is_empty() || (command != "hotspots" && options == ["--json"]))
    {
        return Err(USAGE.into());
    }
    let head = String::from_utf8(git(repo, &["rev-parse", "--verify", "HEAD^{commit}"])?)?;
    let revision = head.trim();
    if command != "hotspots" {
        let report = report::scan(repo, revision, command == "findings")?;
        if options.is_empty() {
            report.print();
        } else {
            println!("{}", serde_json::to_string_pretty(&report)?);
        }
        return Ok(());
    }
    let tree = git(
        repo,
        &["ls-tree", "-rz", "--full-tree", "--name-only", revision],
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
            revision,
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
