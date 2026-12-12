use std::collections::HashMap;
use std::process::Command;

fn git(repo: &str, args: &[&str]) -> Result<Vec<u8>, String> {
    let result = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .map_err(|err| format!("Cannot run git: {err}"))?;
    if !result.status.success() {
        return Err(String::from_utf8_lossy(&result.stderr).trim().to_owned());
    }
    Ok(result.stdout)
}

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

fn main() -> Result<(), String> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [command, repo] = args.as_slice() else {
        return Err("Usage: refinery hotspots <repository>".into());
    };
    if command != "hotspots" {
        return Err("Usage: refinery hotspots <repository>".into());
    }
    let tree = git(
        repo,
        &["ls-tree", "-rz", "--full-tree", "--name-only", "HEAD"],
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
            "HEAD",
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
