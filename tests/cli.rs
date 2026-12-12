use serde_json::Value;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

fn git(repo: &Path, args: &[&str], days_ago: u64) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let date = format!("{} +0000", now - days_ago * 86400);
    let result = Command::new("git")
        .current_dir(repo)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_DATE", &date)
        .env("GIT_COMMITTER_DATE", &date)
        .args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.org",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    String::from_utf8(result.stdout).unwrap().trim().into()
}

fn report(repo: &Path, command: &str) -> Value {
    let result = Command::new(env!("CARGO_BIN_EXE_izanami"))
        .arg(command)
        .arg(repo)
        .arg("--json")
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    serde_json::from_slice(&result.stdout).unwrap()
}

#[test]
fn attributes_edits_to_implementations_in_the_committed_tree() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path();
    git(repo, &["init", "-q"], 0);
    let path = repo.join("busy file.rs");
    let mut commits = vec![];
    for n in 0..=7 {
        let cases = "if a { if b { if c { work(); } } }\n".repeat(6);
        let source = format!(
            "impl Busy {{ fn update() {{ {cases} save({}); }} }}\n\
             impl Stable {{ fn update() {{ {cases} }} }}\n\
             fn simple() {{ save({n}); }}",
            n.min(6)
        );
        fs::write(&path, format!("// revision {n}\n{source}")).unwrap();
        fs::write(repo.join("gen.rs"), format!("// @generated\n{source}")).unwrap();
        fs::write(repo.join("tests.rs"), &source).unwrap();
        fs::write(repo.join("broken.go"), "package broken\nfunc missing(").unwrap();
        git(repo, &["add", "."], 0);
        git(repo, &["commit", "-qm", "fixture"], 8 - n);
        if (1..=6).contains(&n) {
            commits.push(git(repo, &["rev-parse", "HEAD"], 0));
        }
    }
    fs::write(&path, "fn dirty() {}").unwrap();
    let metrics = report(repo, "complexity");
    assert_eq!(metrics["functions"].as_array().unwrap().len(), 3);
    assert_eq!(metrics["skipped_files"][0], "broken.go");
    let result = report(repo, "findings");
    assert_eq!(result["revision"], git(repo, &["rev-parse", "HEAD"], 0));
    let findings = result["findings"].as_array().unwrap();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0]["name"], "Busy::update");
    assert_eq!(findings[0]["active_days"], 6);
    commits.reverse();
    assert_eq!(findings[0]["commits"], serde_json::json!(commits));
}

#[test]
fn one_day_bursts_and_old_work_do_not_fill_the_backlog() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path();
    git(repo, &["init", "-q"], 0);
    for n in 0..14 {
        let cases = "if a { if b { if c { work() } } }\n".repeat(7);
        let source = format!("package main\nfunc edit() {{ {cases} save({n}) }}\n");
        fs::write(repo.join("app.go"), &source).unwrap();
        fs::write(repo.join("app_test.go"), &source).unwrap();
        git(repo, &["add", "."], 0);
        git(
            repo,
            &["commit", "-qm", "fixture"],
            if n < 7 { 120 - n } else { 1 },
        );
    }
    let metrics = report(repo, "complexity");
    assert_eq!(metrics["functions"].as_array().unwrap().len(), 1);
    assert_eq!(metrics["functions"][0]["cognitive"], 42);
    assert_eq!(report(repo, "findings")["findings"], serde_json::json!([]));
}
