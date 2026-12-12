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

fn run(db: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_izanami"))
        .env("IZANAMI_DB", db)
        .args(args)
        .output()
        .unwrap()
}

fn cli(db: &Path, args: &[&str]) -> String {
    let result = run(db, args);
    assert!(
        result.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    String::from_utf8(result.stdout).unwrap()
}

fn seed(repo: &Path) {
    git(repo, &["init", "-q"], 0);
    for n in 0..=6 {
        let cases = "if a { if b { if c { work(); } } }\n".repeat(6);
        fs::write(
            repo.join("lib.rs"),
            format!("fn busy() {{ {cases} save({n}); }}"),
        )
        .unwrap();
        git(repo, &["add", "."], 0);
        git(repo, &["commit", "-qm", "edit"], 10 - n);
    }
}

fn commit_fixture(repo: &Path, files: &[(&str, &str)]) {
    git(repo, &["init", "-q"], 0);
    for (name, contents) in files {
        let path = repo.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }
    git(repo, &["add", "."], 0);
    git(repo, &["commit", "-qm", "fixture"], 0);
}

#[test]
fn states_checks_committed_rust_guards_and_terminal_states() {
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path();
    let db = repo.join("unused.sqlite3");
    let source = r#"enum Phase { Idle, Sending(u64), Done { ok: bool } }
struct Job { phase: Phase }
impl Job {
    fn advance(&mut self) {
        match self.phase {
            Phase::Idle => self.phase = Phase::Sending(1),
            Phase::Sending(_) => { self.phase = Phase::Done { ok: true }; }
            Phase::Done { .. } => {}
        }
    }
    fn retry(&mut self) {
        if let Phase::Done { ok: false } = &self.phase {
            self.phase = Phase::Idle;
        }
    }
    #[cfg(test)]
    fn fake(&mut self) { self.phase = Phase::Idle; }
}"#;
    let mut policy = serde_json::json!({"machines":[{
        "path":"src/job.rs","owner":"Job","field":"phase","type":"Phase",
        "transitions":[{"from":"Idle","to":["Sending"]},
                       {"from":"Sending","to":["Done"]},{"from":"Done","to":[]}]
    }]});
    commit_fixture(
        repo,
        &[
            ("src/job.rs", source),
            (".izanami/states.json", &policy.to_string()),
            ("src/other.rs", "enum Phase { Unrelated }"),
            ("broken.rs", "fn broken("),
        ],
    );
    let path = repo.to_str().unwrap();
    fs::write(repo.join("src/job.rs"), "").unwrap();
    policy["machines"][0]["transitions"][2]["to"] = serde_json::json!(["Idle"]);
    let local = repo.join(".izanami/states.json");
    fs::write(&local, policy.to_string()).unwrap();
    let checked = run(&db, &["states", path, "--json", "--check"]);
    assert!(!checked.status.success());
    let result: Value = serde_json::from_slice(&checked.stdout).unwrap();
    assert_eq!(result["revision"], git(repo, &["rev-parse", "HEAD"], 0));
    assert_eq!(result["diagnostics"], serde_json::json!([]));
    let writes = result["machines"][0]["writes"].as_array().unwrap();
    assert_eq!(writes.len(), 3);
    assert_eq!(writes[0]["to"], "Sending");
    assert_eq!(writes[1]["to"], "Done");
    assert_eq!(writes[2]["guard_line"], 12);
    assert_eq!(result["violations"].as_array().unwrap().len(), 1);
    assert_eq!(result["violations"][0]["line"], 13);
    assert!(
        result["violations"][0]["evidence"]
            .as_str()
            .unwrap()
            .contains("Done -> Idle")
    );
    cli(
        &db,
        &[
            "states",
            path,
            "--rules",
            local.to_str().unwrap(),
            "--check",
        ],
    );
    assert!(!db.exists());
}

#[test]
fn states_discovers_go_receivers_and_separates_unknown_writes() {
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path();
    let db = repo.join("unused.sqlite3");
    let source = r#"package jobs
type Mode int
const (
    Idle Mode = iota
    Busy
    Done
)
type Worker struct { mode Mode }
func (w *Worker) step(next Mode) {
    switch w.mode {
    case Idle: w.mode = Busy
    case Busy: w.mode = Done
    }
    if w.mode == Done {
        w.mode = Idle
        w.mode = next
    }
    if w.mode != Done { w.mode = Busy }
}
func (w *Worker) shadow(Busy Mode) {
    if w.mode == Done { w.mode = Busy }
}
func (w *Worker) indirect() {
    if w.mode == Done { w.reset(); w.mode = Busy }
}
func (w *Worker) cascade() {
    switch w.mode {
    case Busy: fallthrough
    case Done: w.mode = Busy
    }
}
"#;
    commit_fixture(
        repo,
        &[
            ("job.go", source),
            ("job_test.go", source),
            ("vendor/bin.go", source),
        ],
    );
    let path = repo.to_str().unwrap();
    let args = ["states", path, "--json"];
    let json = cli(&db, &args);
    assert_eq!(json, cli(&db, &args));
    let report: Value = serde_json::from_str(&json).unwrap();
    assert_eq!(report["configured"], false);
    assert_eq!(report["machines"].as_array().unwrap().len(), 1);
    let machine = &report["machines"][0];
    assert_eq!(
        machine["states"],
        serde_json::json!({"Idle":4,"Busy":5,"Done":6})
    );
    let writes = &machine["writes"];
    assert_eq!(writes[0]["from"], "Idle");
    assert_eq!(writes[1]["from"], "Busy");
    assert_eq!(writes[2]["from"], "Done");
    assert_eq!(writes[2]["to"], "Idle");
    assert!(writes[3]["from"].is_null() && writes[3]["to"].is_null());
    assert!(writes[4]["from"].is_null());
    assert_eq!(report["violations"], serde_json::json!([]));
    assert!(writes[5]["to"].is_null());
    assert!(writes[6]["from"].is_null());
    assert!(writes[7]["from"].is_null());
    assert_eq!(report["diagnostics"].as_array().unwrap().len(), 1);
    assert!(
        report["diagnostics"][0]
            .as_str()
            .unwrap()
            .contains("16, 18, 21, 24, 29")
    );
    assert!(!run(&db, &["states", path, "--check"]).status.success());
    let policy = serde_json::json!({"machines":[{
        "path":"job.go","owner":"Worker","field":"mode","type":"Mode",
        "transitions":[{"from":"Idle","to":["Busy"]},{"from":"Busy","to":["Done"]},{"from":"Done","to":["Idle"]}]
    }]});
    fs::write(repo.join("rules.json"), policy.to_string()).unwrap();
    let checked = run(
        &db,
        &[
            "states",
            path,
            "--check",
            "--rules",
            repo.join("rules.json").to_str().unwrap(),
            "--json",
        ],
    );
    assert!(!checked.status.success());
    let checked: Value = serde_json::from_slice(&checked.stdout).unwrap();
    assert_eq!(checked["violations"], serde_json::json!([]));
    assert_eq!(checked["diagnostics"], report["diagnostics"]);
}

#[test]
fn states_rejects_invalid_policies_and_reports_type_drift_and_gaps() {
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path();
    let db = repo.join("unused.sqlite3");
    commit_fixture(
        repo,
        &[
            (
                "lib.rs",
                r#"enum Phase { A, C }
struct Job { state: Phase }
impl Job {
    fn reset(&mut self) {
        if self.state == Phase::C { self.state = Phase::A; }
    }
}"#,
            ),
            ("bad.rs", "enum S {"),
            (
                "ambiguous.rs",
                r#"enum Phase { A, B }
struct Job {
    #[cfg(unix)] state: Phase,
    #[cfg(not(unix))] state: String,
}"#,
            ),
        ],
    );
    let file = repo.join("rules.json");
    let check = |rule: &Value| {
        fs::write(&file, serde_json::json!({"machines":[rule]}).to_string()).unwrap();
        let output = run(
            &db,
            &[
                "states",
                repo.to_str().unwrap(),
                "--check",
                "--rules",
                file.to_str().unwrap(),
                "--json",
            ],
        );
        assert!(!output.status.success());
        output.stdout
    };
    let mut rule = serde_json::json!({"path":"lib.rs","owner":"Job","field":"state","type":"Phase",
        "transitions":[{"from":"A","to":["B"]},{"from":"B","to":[]}]});
    let drift: Value = serde_json::from_slice(&check(&rule)).unwrap();
    assert_eq!(drift["violations"].as_array().unwrap().len(), 2);
    assert_eq!(drift["machines"][0]["writes"][0]["from"], "C");
    rule["type"] = "Other".into();
    let changed: Value = serde_json::from_slice(&check(&rule)).unwrap();
    assert_eq!(changed["violations"][0]["line"], 2);
    for file in ["bad.rs", "missing.rs", "ambiguous.rs"] {
        rule["path"] = file.into();
        let gap: Value = serde_json::from_slice(&check(&rule)).unwrap();
        assert!(gap["diagnostics"][0].is_string());
        assert_eq!(gap["violations"], serde_json::json!([]));
    }
    rule["transitions"][0]["to"] = serde_json::json!(["Typo"]);
    assert!(check(&rule).is_empty());
    rule["transitions"][1]["from"] = "A".into();
    assert!(check(&rule).is_empty());
}

#[test]
fn docs_resolves_committed_markdown_paths_and_anchors_at_the_editable_line() {
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path();
    let db = repo.join("unused.sqlite3");
    commit_fixture(
        repo,
        &[
            (
                "docs/guide.md",
                r#"# Start here
[here](#start-here) [root](/) [docs](./) [source](../src/main.rs#L100)
[help](../Help%20File.MARKDOWN?view=1#using-cli-1) [explicit](../Help%20File.MARKDOWN#custom)
[old](../Help%20File.MARKDOWN#renamed)
![image](assets/missing.png "example")
[first][manual] [second][manual]
[web](https://example.org/nope) [mail](mailto:a@example.org) [cdn](//cdn.example.org/file) <a@example.org>
`[literal](ignore.md)` <!-- [comment](ignore.md) -->

```md
[example](ignore.md)
```

[manual]: ../deleted.md
"#,
            ),
            (
                "Help File.MARKDOWN",
                "# Using `cli`\n## Using **CLI**!\n<a name=\"custom\"></a>\n",
            ),
            ("src/main.rs", ""),
        ],
    );
    fs::write(repo.join("docs/guide.md"), "").unwrap();
    fs::write(repo.join("deleted.md"), "").unwrap();
    let path = repo.to_str().unwrap();
    let json = cli(&db, &["docs", path, "--json"]);
    let report: Value = serde_json::from_str(&json).unwrap();
    assert_eq!(report["revision"], git(repo, &["rev-parse", "HEAD"], 0));
    assert!(report["fixture"].is_null());
    assert_eq!(report["documents"], 2);
    assert_eq!(report["references"], 9);
    assert_eq!(report["diagnostics"], serde_json::json!([]));
    let findings = report["findings"].as_array().unwrap();
    assert_eq!(findings.len(), 3, "{json}");
    assert_eq!(findings[0]["kind"], "missing-anchor");
    assert_eq!(findings[0]["line"], 4);
    assert_eq!(findings[1]["kind"], "missing-path");
    assert_eq!(findings[1]["line"], 5);
    assert!(
        findings[1]["expected"]
            .as_str()
            .unwrap()
            .contains("docs/assets/missing.png")
    );
    assert_eq!(findings[2]["line"], 14);
    assert_eq!(findings[2]["evidence"], "../deleted.md");
    let checked = run(&db, &["docs", path, "--json", "--check"]);
    assert!(!checked.status.success());
    assert_eq!(checked.stdout, json.as_bytes());
    assert!(!db.exists());
}

#[test]
fn docs_matches_versioned_commands_and_renamed_flags_without_running_examples() {
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path();
    let db = repo.join("unused.sqlite3");
    let fixture = r#"{"version":1,"commands":{"tool":{
        "options":["--config"],
        "subcommands":{"repo":{"subcommands":{"list":{
            "flags":["--json","-j"],"options":["--format"],"renamed":{"--output":"--format"}
        }}}}
    }}}"#;
    let marker = repo.join("executed");
    let markdown = format!(
        r#"Use `tool repo delete` or `tool repo list --missing`.

```sh
$ tool --config "two words" repo list \
  --output=json --another
tool repo list --format "--output" -j -- --ignored
tool repo list --format=json --json # --ignored
tool repo list --ignored | cat
tool repo list $(touch "{}") --ignored
touch "{}"
other --ignored
```

```sh ignore
tool repo list --ignored
```

```text
tool repo list --ignored
```
"#,
        marker.display(),
        marker.display()
    );
    commit_fixture(
        repo,
        &[("README.md", &markdown), (".izanami/help.json", fixture)],
    );
    fs::write(repo.join(".izanami/help.json"), "{}").unwrap();
    let path = repo.to_str().unwrap();
    let json = cli(&db, &["docs", path, "--json"]);
    let report: Value = serde_json::from_str(&json).unwrap();
    assert_eq!(report["fixture"], ".izanami/help.json");
    assert_eq!(report["examples"], 5);
    let findings = report["findings"].as_array().unwrap();
    assert_eq!(findings.len(), 3, "{json}");
    assert_eq!(findings[0]["kind"], "unknown-command");
    assert_eq!(findings[0]["line"], 1);
    assert_eq!(findings[0]["evidence"], "delete");
    assert_eq!(findings[1]["kind"], "unknown-flag");
    assert_eq!(findings[1]["evidence"], "--missing");
    assert_eq!(findings[2]["kind"], "renamed-flag");
    assert_eq!(findings[2]["path"], "README.md");
    assert_eq!(findings[2]["line"], 5);
    assert_eq!(findings[2]["evidence"], "--output");
    assert_eq!(findings[2]["suggestion"], "Replace --output with --format.");
    assert!(
        findings[2]["expected"]
            .as_str()
            .unwrap()
            .contains("tool repo list")
    );
    assert!(cli(&db, &["docs", path]).contains("Acceptance:"));
    assert!(!marker.exists());
    assert!(!db.exists());
}

#[test]
fn docs_check_distinguishes_links_only_from_missing_or_invalid_coverage() {
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path();
    let db = repo.join("unused.sqlite3");
    commit_fixture(
        repo,
        &[
            ("README.md", "[self](README.md) `tool scan --json`"),
            (
                "v1.json",
                r#"{"version":1,"commands":{"tool":{"subcommands":{"scan":{"flags":["--json"]}}}}}"#,
            ),
            ("v2.json", r#"{"version":2,"commands":{"tool":{}}}"#),
            (
                "renames.json",
                r#"{"version":1,"commands":{"tool":{"renamed":{"--old":"--missing"}}}}"#,
            ),
        ],
    );
    let path = repo.to_str().unwrap();
    assert!(cli(&db, &["docs", path, "--check"]).contains("Links only"));
    assert!(
        cli(&db, &["docs", path, "--fixture", "v1.json", "--check"]).contains("CLI examples: 1")
    );
    for bad in ["missing.json", "v2.json", "renames.json"] {
        let result = run(&db, &["docs", path, "--fixture", bad]);
        assert!(!result.status.success());
        assert!(String::from_utf8_lossy(&result.stderr).contains(bad));
    }
    fs::write(repo.join("bad.md"), [0xff]).unwrap();
    git(repo, &["add", "bad.md"], 0);
    git(repo, &["commit", "-qm", "unreadable documentation"], 0);
    let result = run(&db, &["docs", path, "--check", "--json"]);
    assert!(!result.status.success());
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert!(
        report["diagnostics"][0]
            .as_str()
            .unwrap()
            .contains("bad.md")
    );
    assert_eq!(report["findings"], serde_json::json!([]));
}

fn architecture_fixture(repo: &Path, files: &[(&str, &str)], rules: Value) {
    fs::create_dir(repo.join(".izanami")).unwrap();
    fs::write(repo.join(".izanami/architecture.json"), rules.to_string()).unwrap();
    commit_fixture(repo, files);
}

#[test]
fn rust_architecture_traces_shortest_paths_and_ignores_uncommitted_changes() {
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path();
    let db = repo.join("unused.sqlite3");
    architecture_fixture(
        repo,
        &[
            ("src/lib.rs", "mod ui; mod a; mod b; mod db; mod utility;"),
            (
                "src/ui/mod.rs",
                r#"mod view {
    use crate::{b::B,
        a::{A as First, helper}};
    use super::super::a::A;
    // use crate::db::Store;
    const TEXT: &str = "crate::db::open()";
    #[cfg(test)]
    mod tests { use crate::db::*; }
}
use self::view as screen;"#,
            ),
            (
                "src/a.rs",
                "pub struct A; pub fn helper() {}\npub use crate::db::*;\nuse crate::ui;",
            ),
            ("src/b.rs", "pub struct B; fn load() { crate::db::open(); }"),
            ("src/db.rs", "pub struct Store; pub fn open() {}"),
            ("src/utility.rs", "use crate::db::Store;"),
            ("src/orphan.rs", "use crate::db::Store;"),
        ],
        serde_json::json!({"deny":[
            {"name":"direct","root":"src/lib.rs","from":"crate::ui::**","to":"crate::db"},
            {"name":"layer","root":"src/lib.rs","from":"crate::ui::**","to":"crate::db","transitive":true},
            {"name":"calls","root":"src/lib.rs","from":"crate::b","to":"crate::db"}
        ]}),
    );
    fs::write(repo.join("src/a.rs"), "").unwrap();
    fs::write(repo.join(".izanami/architecture.json"), "{}").unwrap();
    let args = ["architecture", repo.to_str().unwrap(), "--json"];
    let output = cli(&db, &args);
    let result: Value = serde_json::from_str(&output).unwrap();
    let graph = &result["graphs"]["src/lib.rs"];
    assert_eq!(result["partial"], false);
    assert_eq!(graph["diagnostics"], serde_json::json!([]));
    assert_eq!(graph["modules"].as_array().unwrap().len(), 7);
    assert!(
        graph["edges"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["from"] == "crate::ui" && e["to"] == "crate::ui::view")
    );
    assert_eq!(result["revision"], git(repo, &["rev-parse", "HEAD"], 0));
    let violations = result["violations"].as_array().unwrap();
    assert_eq!(violations.len(), 3);
    assert_eq!(violations[0]["chain"].as_array().unwrap().len(), 3);
    assert_eq!(violations[1]["rule"], "layer");
    let chain = violations[1]["chain"].as_array().unwrap();
    assert_eq!(chain.len(), 2);
    assert_eq!(chain[0]["from"], "crate::ui::view");
    assert_eq!(chain[0]["to"], "crate::a");
    assert_eq!(chain[0]["line"], 3);
    assert_eq!(chain[1]["path"], "src/a.rs");
    assert_eq!(chain[1]["line"], 2);
    assert_eq!(chain[1]["to"], "crate::db");
    assert_eq!(violations[2]["chain"][0]["reference"], "crate::db::open");
    let checked = run(&db, &[args[0], args[1], args[2], "--check"]);
    assert!(!checked.status.success());
    assert_eq!(checked.stdout, output.as_bytes());
    assert!(!db.exists());
}

#[test]
fn go_architecture_uses_import_paths_and_keeps_nested_modules_separate() {
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path();
    let db = repo.join("unused.sqlite3");
    architecture_fixture(
        repo,
        &[
            ("go.mod", "module example.org/app\n"),
            (
                "ui/view.go",
                "package ui\nimport (\n alias `example.org/app/api`\n _ \"example.org/app/child\"\n)\n",
            ),
            (
                "ui/view_test.go",
                "package ui\nimport _ \"example.org/app/db\"\n",
            ),
            (
                "ui/generated.go",
                "// Code generated by foo. DO NOT EDIT.\npackage ui\nimport _ \"example.org/app/db\"\n",
            ),
            (
                "ui2/view.go",
                "package ui2\nimport _ \"example.org/app/db\"\n",
            ),
            (
                "api/app.go",
                "package api\nimport . \"example.org/app/db\"\n",
            ),
            ("db/store.go", "package storage\n"),
            ("child/go.mod", "module example.org/app/child\n"),
            (
                "child/main.go",
                "package main\nimport _ \"example.org/app/db\"\n",
            ),
        ],
        serde_json::json!({"deny":[
            {"name":"direct","root":"go.mod","from":"example.org/app/ui/**","to":"example.org/app/db"}
        ]}),
    );
    let path = repo.to_str().unwrap();
    assert!(cli(&db, &["architecture", path, "--check"]).contains("violations: 0"));
    let local = repo.join("local.json");
    let mut rules: Value =
        serde_json::from_slice(&fs::read(repo.join(".izanami/architecture.json")).unwrap())
            .unwrap();
    rules["deny"][0]["transitive"] = true.into();
    fs::write(&local, rules.to_string()).unwrap();
    let result: Value = serde_json::from_str(&cli(
        &db,
        &[
            "architecture",
            path,
            "--rules",
            local.to_str().unwrap(),
            "--json",
        ],
    ))
    .unwrap();
    let graph = &result["graphs"]["go.mod"];
    assert_eq!(graph["modules"].as_array().unwrap().len(), 4);
    assert_eq!(graph["edges"].as_array().unwrap().len(), 3);
    assert_eq!(result["violations"].as_array().unwrap().len(), 1);
    let chain = &result["violations"][0]["chain"];
    assert_eq!(chain[0]["path"], "ui/view.go");
    assert_eq!(chain[0]["line"], 3);
    assert_eq!(chain[1]["from"], "example.org/app/api");
    assert_eq!(chain[1]["to"], "example.org/app/db");
    assert!(!db.exists());
}

#[test]
fn architecture_check_rejects_incomplete_graphs_and_invalid_rules() {
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path();
    let db = repo.join("unused.sqlite3");
    architecture_fixture(
        repo,
        &[
            (
                "lib.rs",
                "mod src { use crate::platform::run; use crate::adapter; } mod db {} mod broken;\n#[cfg(unix)] mod platform { use crate::db; }\n#[cfg(windows)] mod platform {}\n#[path=\"other.rs\"] mod adapter;",
            ),
            ("adapter.rs", "use crate::db;"),
            ("other.rs", ""),
            ("broken.rs", "fn incomplete("),
        ],
        serde_json::json!({"deny":[
            {"name":"ambiguous","root":"lib.rs","from":"crate::src","to":"crate::db","transitive":true},
            {"name":"typo","root":"lib.rs","from":"crate::missing","to":"crate::db"}
        ]}),
    );
    let path = repo.to_str().unwrap();
    let result: Value = serde_json::from_str(&cli(&db, &["architecture", path, "--json"])).unwrap();
    assert_eq!(result["violations"], serde_json::json!([]));
    assert_eq!(result["partial"], true);
    let diagnostics = result["graphs"]["lib.rs"]["diagnostics"].to_string();
    for expected in [
        "broken.rs",
        "ambiguous declarations",
        "crate::missing",
        "crate::adapter",
    ] {
        assert!(diagnostics.contains(expected), "{diagnostics}");
    }
    assert!(
        !run(&db, &["architecture", path, "--check"])
            .status
            .success()
    );
    let local = repo.join("bad.json");
    fs::write(&local, r#"{"deny":[{"name":"a","root":"lib.rs","from":"crate::src","to":"crate::db","transitve":true}]}"#).unwrap();
    let bad = run(
        &db,
        &["architecture", path, "--rules", local.to_str().unwrap()],
    );
    assert!(!bad.status.success());
    assert!(String::from_utf8_lossy(&bad.stderr).contains("transitve"));
}

#[test]
fn cargo_imports_match_committed_declarations_and_keep_conditional_uses_out_of_the_backlog() {
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("backlog.sqlite3");
    let repo = temp.path().join("repo");
    fs::create_dir_all(repo.join("member")).unwrap();
    git(&repo, &["init", "-q"], 0);
    let manifest = repo.join("member/Cargo.toml");
    fs::write(
        &manifest,
        r#"[package]
name = "member"
[dependencies]
  plain = "1"
optional = { version = "1", optional = true }
shared.workspace = true
tls = "1"
ambiguous = "1"
[features]
secure = ["dep:optional", "tls/native"]
[target.'cfg(unix)'.dependencies]
unix = "1"
[dev-dependencies]
ambiguous = "1"
[build-dependencies]
generator = "1"
"#,
    )
    .unwrap();
    git(&repo, &["add", "."], 0);
    git(&repo, &["commit", "-qm", "manifest"], 1);
    let head = git(&repo, &["rev-parse", "HEAD"], 0);
    fs::write(&manifest, "[package]\nname = 'dirty'").unwrap();
    let report = temp.path().join("machete.json");
    let input = serde_json::json!({"crates":[{
        "package_name":"member", "manifest_path":"./member/Cargo.toml",
        "unused":["optional","plain","shared","tls","ambiguous","unix","plain"],
        "unused_build":["generator"], "ignored_used":[]
    }]});
    fs::write(&report, input.to_string()).unwrap();
    let mut args = vec![
        "dependencies",
        repo.to_str().unwrap(),
        report.to_str().unwrap(),
        "--tool",
        "cargo-machete",
        "--revision",
        &head,
        "--json",
    ];
    let preview: Value = serde_json::from_str(&cli(&db, &args)).unwrap();
    assert!(!db.exists());
    assert!(
        preview["observations"]
            .as_array()
            .unwrap()
            .iter()
            .all(|o| o["excluded"].is_string())
    );
    args.extend([
        "--target",
        "all",
        "--features",
        "all",
        "--save",
        "--complete",
    ]);
    let saved: Value = serde_json::from_str(&cli(&db, &args)).unwrap();
    assert_eq!(saved["observations"].as_array().unwrap().len(), 8);
    let list = || -> Value { serde_json::from_str(&cli(&db, &["findings", "--json"])).unwrap() };
    let results = list();
    assert_eq!(results.as_array().unwrap().len(), 1);
    assert_eq!(results[0]["path"], "member/Cargo.toml");
    assert_eq!(results[0]["start"], 4);
    assert_eq!(results[0]["name"], "plain");
    assert_eq!(results[0]["rule"], "unused-dependency");
    assert_eq!(results[0]["revision"], head);

    for invalid in [
        input.to_string().replace("./member/", "../member/"),
        input.to_string().replace("plain", "not-declared"),
        r#"{"crates":[{"manifest_path":"member/Cargo.toml","package_name":"member"}]}"#.into(),
    ] {
        fs::write(&report, invalid).unwrap();
        assert!(!run(&db, &args).status.success());
    }
    fs::write(&report, "{}").unwrap();
    git(&repo, &["commit", "-qam", "changed"], 0);
    assert!(!run(&db, &args).status.success());
    assert_eq!(list(), results);
}

#[test]
fn imports_preserve_hotspots_and_isolate_history_and_review_decisions_by_build_context() {
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("backlog.sqlite3");
    let repo = temp.path().join("repo");
    fs::create_dir(&repo).unwrap();
    seed(&repo);
    let manifest = repo.join("Cargo.toml");
    let text =
        "[package]\nname='sample'\n[dependencies]\nunused='1'\n[dev-dependencies]\nhelper='2'\n";
    fs::write(&manifest, text).unwrap();
    git(&repo, &["add", "."], 0);
    git(&repo, &["commit", "-qm", "manifest"], 2);
    let report = temp.path().join("udeps.json");
    let input = serde_json::json!({"success":false, "unused_deps":{"sample 0.1.0":{
        "manifest_path":manifest.canonicalize().unwrap(), "normal":["unused"],
        "development":["helper"], "build":[]
    }}, "note":null});
    let import = |features: &str, complete: bool| {
        let head = git(&repo, &["rev-parse", "HEAD"], 0);
        let mut args = vec![
            "dependencies",
            repo.to_str().unwrap(),
            report.to_str().unwrap(),
            "--tool",
            "cargo-udeps",
            "--revision",
            &head,
            "--target",
            "x86_64-unknown-linux-gnu",
            "--features",
            features,
            "--save",
        ];
        if complete {
            args.push("--complete");
        }
        cli(&db, &args);
    };
    let list = || -> Value { serde_json::from_str(&cli(&db, &["findings", "--json"])).unwrap() };
    fs::write(&report, input.to_string()).unwrap();
    import("default,tls", true);
    import("tls,default", true);
    let id = list()[0]["id"].to_string();
    let show = || -> Value { serde_json::from_str(&cli(&db, &["show", &id, "--json"])).unwrap() };
    assert_eq!(show()["history"].as_array().unwrap().len(), 1);
    cli(&db, &["dismiss", &id, "--reason", "generated"]);
    import("default", true);
    cli(&db, &["scan"]);
    let saved = list();
    assert_eq!(saved.as_array().unwrap().len(), 2);
    assert_eq!(saved[0]["name"], "busy");
    assert_eq!(
        saved[1]["context"]["features"],
        serde_json::json!(["default"])
    );
    assert_eq!(saved[1]["stale"], false);
    fs::write(&manifest, format!("# moved\n{text}")).unwrap();
    git(&repo, &["commit", "-qam", "shift declaration"], 1);
    import("default,tls", true);
    assert_eq!(list()[1]["stale"], true);
    cli(&db, &["scan"]);
    let detail = show();
    assert_eq!(detail["finding"]["dismissal"], "generated");
    assert_eq!(detail["finding"]["stale"], false);
    assert_eq!(detail["history"][0]["evidence"]["start"], 5);
    assert_eq!(detail["history"][1]["evidence"]["start"], 4);
    fs::write(&report, r#"{"success":true,"unused_deps":{}}"#).unwrap();
    import("default,tls", false);
    assert_eq!(show()["finding"]["stale"], true);
    assert_eq!(show()["finding"]["active"], true);
    import("default,tls", true);
    assert_eq!(show()["finding"]["active"], false);
    assert_eq!(list().as_array().unwrap().len(), 2);
}

#[test]
fn go_tidy_reviews_only_removed_direct_modules_and_rejects_mismatched_diffs() {
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("backlog.sqlite3");
    let repo = temp.path().join("repo");
    fs::create_dir_all(repo.join("sub")).unwrap();
    git(&repo, &["init", "-q"], 0);
    let manifest = repo.join("sub/go.mod");
    let text = "module example.com/app\n\nrequire (\n\texample.com/drop v1.0.0\n\texample.com/bump v1.0.0\n\texample.com/move v1.0.0\n\texample.com/transitive v1.0.0 // indirect\n)\n";
    fs::write(&manifest, text).unwrap();
    git(&repo, &["add", "."], 0);
    git(&repo, &["commit", "-qm", "go.mod"], 1);
    let head = git(&repo, &["rev-parse", "HEAD"], 0);
    let report = temp.path().join("tidy.diff");
    let diff = "diff current/go.mod tidy/go.mod
--- current/go.mod
+++ tidy/go.mod
@@ -1,8 +1,5 @@
 module example.com/app
\x20
-require (
-\texample.com/drop v1.0.0
-\texample.com/bump v1.0.0
-\texample.com/move v1.0.0
-\texample.com/transitive v1.0.0 // indirect
-)
+require example.com/bump v1.1.0
+
+require example.com/move v1.0.0 // indirect
diff current/go.sum tidy/go.sum
--- current/go.sum
+++ tidy/go.sum
@@ -1,1 +0,0 @@
-example.com/drop v1.0.0 h1:example
";
    fs::write(&report, diff).unwrap();
    let args = [
        "dependencies",
        repo.to_str().unwrap(),
        report.to_str().unwrap(),
        "--tool",
        "go-mod-tidy",
        "--revision",
        &head,
        "--manifest",
        "./sub/go.mod",
        "--json",
        "--save",
        "--complete",
    ];
    let result: Value = serde_json::from_str(&cli(&db, &args)).unwrap();
    assert_eq!(result["observations"].as_array().unwrap().len(), 2);
    assert_eq!(result["observations"][1]["name"], "example.com/transitive");
    assert_eq!(fs::read_to_string(&manifest).unwrap(), text);
    for invalid in [
        diff.replace("drop", "unknown"),
        diff.replace("+require example.com/bump", "+invalid example.com/bump"),
        "diff current/go.mod tidy/go.mod\n".into(),
    ] {
        fs::write(&report, invalid).unwrap();
        assert!(!run(&db, &args).status.success());
    }
    let list = || -> Value { serde_json::from_str(&cli(&db, &["findings", "--json"])).unwrap() };
    let saved = list();
    assert_eq!(saved.as_array().unwrap().len(), 1);
    assert_eq!(saved[0]["name"], "example.com/drop");
    assert_eq!(saved[0]["start"], 4);
    assert_eq!(saved[0]["context"]["manifest"], "sub/go.mod");
    fs::write(&report, "").unwrap();
    cli(&db, &args);
    assert_eq!(list(), serde_json::json!([]));
}

#[test]
fn incremental_scans_reuse_history_when_the_candidate_set_changes() {
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("backlog.sqlite3");
    let repo = temp.path().join("project");
    fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q"], 0);
    let path = repo.to_str().unwrap();
    let nested = "if a { if b { if c { work(); } } }\n".repeat(6);
    let commit = |n: u64, extra: &str| {
        fs::write(
            repo.join("lib.rs"),
            format!("fn busy() {{ {nested} save({n}); }}\nfn rising() {{ {extra} store({n}); }}"),
        )
        .unwrap();
        git(&repo, &["add", "."], 0);
        git(&repo, &["commit", "-qm", "edit"], 10 - n);
    };
    for n in 0..=6 {
        commit(n, "");
    }
    let saved = || -> Value { serde_json::from_str(&cli(&db, &["findings", "--json"])).unwrap() };
    cli(&db, &["scan", path]);
    assert_eq!(saved().as_array().unwrap().len(), 1);
    assert!(cli(&db, &["scan"]).contains("parses: 0)"));

    // Only one new blob, but a second function now needs its full edit history.
    commit(7, &nested);
    assert!(cli(&db, &["scan"]).contains("parses: 1)"));
    let warm = saved();
    assert_eq!(warm.as_array().unwrap().len(), 2);
    for entry in warm.as_array().unwrap() {
        assert_eq!(entry["commits"].as_array().unwrap().len(), 7);
    }
    assert!(cli(&db, &["scan", "--no-cache"]).contains("cache hits: 0,"));
    let detail: Value = serde_json::from_str(&cli(&db, &["show", "1", "--json"])).unwrap();
    assert_eq!(detail["history"].as_array().unwrap().len(), 2);

    // A historical-only cache entry cannot stand in for current measurements.
    commit(3, "");
    assert!(cli(&db, &["scan"]).contains("parses: 1)"));
    assert_eq!(saved()[0]["name"], "busy");
    assert!(cli(&db, &["scan"]).contains("parses: 0)"));
}

#[test]
fn stale_and_unreadable_cache_rows_are_rebuilt_without_changing_the_backlog() {
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("backlog.sqlite3");
    let repo = temp.path().join("project");
    fs::create_dir(&repo).unwrap();
    seed(&repo);
    cli(&db, &["scan", repo.to_str().unwrap()]);
    cli(&db, &["dismiss", "1", "--reason", "intentional"]);
    let conn = rusqlite::Connection::open(&db).unwrap();
    let current = git(&repo, &["rev-parse", "HEAD:lib.rs"], 0);
    let parent = git(&repo, &["rev-parse", "HEAD~1:lib.rs"], 0);
    conn.execute("UPDATE blob_cache SET version=x'00' WHERE oid=?", [current])
        .unwrap();
    conn.execute("UPDATE blob_cache SET payload=x'ff' WHERE oid=?", [parent])
        .unwrap();
    assert!(cli(&db, &["scan"]).contains("parses: 2)"));
    assert!(cli(&db, &["scan"]).contains("parses: 0)"));
    let detail: Value = serde_json::from_str(&cli(&db, &["show", "1", "--json"])).unwrap();
    assert_eq!(detail["history"].as_array().unwrap().len(), 1);
    assert_eq!(detail["finding"]["dismissal"], "intentional");
    assert_eq!(detail["finding"]["active"], true);
}

#[test]
fn shared_blobs_reuse_measurements_but_respect_language_and_parse_failures() {
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("backlog.sqlite3");
    let rust = temp.path().join("rust");
    let copy = temp.path().join("copy");
    fs::create_dir(&rust).unwrap();
    fs::create_dir(&copy).unwrap();
    seed(&rust);
    let root = rust.to_str().unwrap();
    cli(&db, &["scan", root, "--no-cache"]);
    assert!(cli(&db, &["scan", root]).contains("parses: 7)"));

    // Same Git objects in a separate checkout. The Go path is deliberately
    // invalid: a Rust result must not turn it into a successful parse.
    git(&copy, &["init", "-q"], 0);
    for n in (0..=6).rev() {
        let text = git(&rust, &["show", &format!("HEAD~{n}:lib.rs")], 0);
        fs::write(copy.join("copy.rs"), &text).unwrap();
        fs::write(copy.join("invalid.go"), &text).unwrap();
        git(&copy, &["add", "."], 0);
        git(&copy, &["commit", "-qm", "copy"], n + 1);
    }
    for _ in 0..2 {
        let output = cli(&db, &["scan", copy.to_str().unwrap()]);
        assert!(output.contains("partial"));
        assert!(output.contains("parses: 1)"));
    }
    let items: Value = serde_json::from_str(&cli(&db, &["findings", "--json"])).unwrap();
    assert_eq!(items.as_array().unwrap().len(), 2);
    assert!(
        items
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["path"] == "copy.rs" && f["partial"] == true)
    );
}

#[test]
fn backlog_preserves_review_state_and_revision_evidence() {
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("data/backlog.sqlite3");
    let repo = temp.path().join("project");
    fs::create_dir(&repo).unwrap();
    seed(&repo);
    let path = repo.to_str().unwrap();
    cli(&db, &["findings", path, "--json"]);
    assert!(
        !db.exists(),
        "one-off reports must not register repositories"
    );
    cli(&db, &["scan", path]);
    cli(&db, &["scan"]);
    let list = || -> Value { serde_json::from_str(&cli(&db, &["findings", "--json"])).unwrap() };
    let before = list();
    let id = before[0]["id"].to_string();
    let show = || -> Value { serde_json::from_str(&cli(&db, &["show", &id, "--json"])).unwrap() };
    assert_eq!(show()["history"].as_array().unwrap().len(), 1);
    cli(&db, &["dismiss", &id, "--reason", "intentional"]);
    let file = repo.join("lib.rs");
    let original = fs::read_to_string(&file).unwrap();
    fs::write(&file, format!("// shifted\n{original}")).unwrap();
    git(&repo, &["commit", "-qam", "shift lines"], 3);
    cli(&db, &["scan"]);
    assert_eq!(list(), serde_json::json!([]));
    let detail = show();
    assert_eq!(detail["finding"]["dismissal"], "intentional");
    assert_eq!(detail["history"][0]["evidence"]["start"], 2);
    assert_eq!(detail["history"][1]["evidence"]["start"], 1);
    assert_eq!(detail["history"][1]["revision"], before[0]["revision"]);
    cli(&db, &["reopen", &id]);
    assert_eq!(list()[0]["id"], before[0]["id"]);

    fs::write(&file, "fn busy(").unwrap();
    git(&repo, &["commit", "-qam", "parse failure"], 2);
    cli(&db, &["scan"]);
    assert_eq!(list()[0]["stale"], true);
    fs::write(&file, "fn busy() {}").unwrap();
    git(&repo, &["commit", "-qam", "simplify"], 1);
    cli(&db, &["scan"]);
    assert_eq!(list(), serde_json::json!([]));
    assert_eq!(show()["finding"]["active"], false);
}

#[test]
fn dashboard_shares_ranked_evidence_and_guards_review_decisions() {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpStream;
    use std::process::{Child, Stdio};
    use std::time::Duration;

    struct Server(Child);
    impl Drop for Server {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("backlog.sqlite3");
    let repo = temp.path().join("project");
    fs::create_dir(&repo).unwrap();
    seed(&repo);
    cli(&db, &["scan", repo.to_str().unwrap()]);
    let mut server = Server(
        Command::new(env!("CARGO_BIN_EXE_izanami"))
            .env("IZANAMI_DB", &db)
            .args(["dashboard", "--port", "0"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut url = String::new();
    BufReader::new(server.0.stdout.take().unwrap())
        .read_line(&mut url)
        .unwrap();
    let origin = url.trim();
    assert!(origin.starts_with("http://127.0.0.1:"));
    let host = origin.strip_prefix("http://").unwrap();
    let request = |path: &str, authority: &str, source: &str, body: &str, status: u16| {
        let mut socket = TcpStream::connect(host).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let method = if body.is_empty() { "GET" } else { "POST" };
        write!(
            socket,
            "{method} {path} HTTP/1.0\r\nHost: {authority}\r\nOrigin: {source}\r\n\
             Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let mut response = String::new();
        socket.read_to_string(&mut response).unwrap();
        let (headers, body) = response.split_once("\r\n\r\n").unwrap();
        assert!(
            headers.starts_with(&format!("HTTP/1.0 {status} ")),
            "{response}"
        );
        body.to_owned()
    };
    let read =
        |path| -> Value { serde_json::from_str(&request(path, host, origin, "", 200)).unwrap() };
    let post = |payload: &Value, status| {
        request("/api/review", host, origin, &payload.to_string(), status);
    };
    let initial = read("/api/backlog");
    let entries: Value = serde_json::from_str(&cli(&db, &["findings", "--all", "--json"])).unwrap();
    assert_eq!(initial["findings"], entries);
    assert_eq!(initial["repositories"][0]["scans"][0]["hotspots"], 1);
    let id = entries[0]["id"].as_i64().unwrap();
    let snapshot = &initial["repositories"][0]["snapshot"];
    let history = format!("/api/history/{id}");
    let detail: Value =
        serde_json::from_str(&cli(&db, &["show", &id.to_string(), "--json"])).unwrap();
    assert_eq!(read(&history), detail["history"]);
    let mut dismiss =
        serde_json::json!({"action":"dismiss","id":id,"snapshot":snapshot,"reason":"   "});
    post(&dismiss, 400);
    dismiss["reason"] = "intentional".into();
    request("/api/backlog", "example.org", origin, "", 403);
    request(
        "/api/review",
        host,
        "https://example.org",
        &dismiss.to_string(),
        403,
    );
    post(&dismiss, 200);
    assert_eq!(cli(&db, &["findings", "--json"]).trim(), "[]");
    assert_eq!(
        read("/api/backlog")["repositories"][0]["scans"][0]["hotspots"],
        1
    );
    let mut reopen =
        serde_json::json!({"action":"reopen","id":id,"snapshot":snapshot,"previous":"intentional"});
    cli(
        &db,
        &["dismiss", &id.to_string(), "--reason", "new decision"],
    );
    post(&reopen, 409);
    assert_eq!(
        read("/api/backlog")["findings"][0]["dismissal"],
        "new decision"
    );
    reopen["previous"] = "new decision".into();
    post(&reopen, 200);
    assert_eq!(read("/api/backlog")["findings"], entries);

    fs::write(repo.join("lib.rs"), "fn busy(").unwrap();
    git(&repo, &["commit", "-qam", "partial"], 0);
    cli(&db, &["scan"]);
    let updated = read("/api/backlog");
    assert_eq!(updated["findings"][0]["stale"], true);
    assert_eq!(updated["repositories"][0]["scans"][0]["partial"], true);
    assert_eq!(updated["repositories"][0]["scans"][1]["hotspots"], 1);
    post(&dismiss, 409);
    dismiss["snapshot"] = updated["repositories"][0]["snapshot"].clone();
    cli(&db, &["repo", "remove", "1"]);
    assert_eq!(read("/api/backlog")["repositories"], serde_json::json!([]));
    request(&history, host, origin, "", 404);
    post(&dismiss, 409);
}

#[test]
fn catalogue_isolates_repositories_and_continues_after_a_failed_scan() {
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("backlog.sqlite3");
    let first = temp.path().join("first");
    let second = temp.path().join("second");
    for repo in [&first, &second] {
        fs::create_dir(repo).unwrap();
        seed(repo);
        let path = repo.to_str().unwrap();
        cli(&db, &["repo", "add", path]);
        cli(&db, &["repo", "add", &format!("{path}/.")]);
    }
    let nested = first.join("nested");
    fs::create_dir(&nested).unwrap();
    assert!(
        !run(&db, &["repo", "add", nested.to_str().unwrap()])
            .status
            .success()
    );
    assert_eq!(cli(&db, &["repo", "list"]).lines().count(), 2);
    cli(&db, &["scan", first.to_str().unwrap()]);
    fs::rename(&first, temp.path().join("moved")).unwrap();
    assert!(!run(&db, &["scan"]).status.success());
    let results: Value = serde_json::from_str(&cli(&db, &["findings", "--json"])).unwrap();
    assert_eq!(results.as_array().unwrap().len(), 2);
    assert_ne!(results[0]["id"], results[1]["id"]);
    assert_ne!(results[0]["repository"], results[1]["repository"]);
    let catalogue = cli(&db, &["repo", "list"]);
    let id = catalogue.split_whitespace().next().unwrap();
    cli(&db, &["repo", "remove", id]);
    cli(&db, &["scan"]);
    let remaining: Value = serde_json::from_str(&cli(&db, &["findings", "--json"])).unwrap();
    assert_eq!(remaining.as_array().unwrap().len(), 1);
    assert_eq!(remaining[0]["id"], results[1]["id"]);
}

#[test]
fn duplicate_variants_keep_exact_copies_and_renamed_candidates_distinct() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("alpha");
    let b = dir.path().join("beta");
    let implementation = |name: &str, param: &str, local: &str| {
        let steps = format!("{local} = adjust({local}, {param}, 42);\n").repeat(6);
        format!(
            "fn {name}({param}: i32) -> i32 {{
            let mut {local} = initial({param});
            {steps}
            {local}
        }}"
        )
    };
    let original = implementation("score", "input", "total");
    for repo in [&a, &b] {
        fs::create_dir(repo).unwrap();
        git(repo, &["init", "-q"], 0);
    }
    fs::write(a.join("score.rs"), &original).unwrap();
    fs::write(a.join("tests.rs"), &original).unwrap();
    fs::write(a.join("output.rs"), format!("// @generated\n{original}")).unwrap();
    fs::write(a.join("small.rs"), "fn a() { run(); } fn b() { run(); }").unwrap();
    fs::write(
        b.join("copy.rs"),
        original
            .replace("score", "copy")
            .replace("let mut", "// copy\nlet   mut"),
    )
    .unwrap();
    fs::write(
        b.join("local.rs"),
        implementation("calculate", "value", "sum"),
    )
    .unwrap();
    fs::write(b.join("other.rs"), original.replace("adjust", "check")).unwrap();
    fs::write(b.join("literal.rs"), original.replace("42", "43")).unwrap();
    fs::write(b.join("broken.rs"), "fn broken(").unwrap();
    for repo in [&a, &b] {
        git(repo, &["add", "."], 0);
        git(repo, &["commit", "-qm", "fixture"], 0);
    }
    fs::write(a.join("score.rs"), "fn dirty() {}").unwrap();
    let db = dir.path().join("unused.db");
    let (left, right) = (a.to_str().unwrap(), b.to_str().unwrap());
    let text = cli(&db, &["duplicates", left, right, "--json"]);
    assert_eq!(text, cli(&db, &["duplicates", right, left, left, "--json"]));
    assert!(!db.exists());
    let result: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(result["repositories"][1]["skipped_files"][0], "broken.rs");
    assert_eq!(result["groups"].as_array().unwrap().len(), 1);
    let group = &result["groups"][0];
    assert_eq!(group["kind"], "candidate");
    let copies = group["locations"].as_array().unwrap();
    assert_eq!(copies.len(), 3);
    assert_eq!(copies[0]["name"], "score");
    assert_eq!(copies[1]["name"], "copy");
    assert_eq!(copies[2]["name"], "calculate");
    assert_eq!(copies[0]["variant"], copies[1]["variant"]);
    assert_ne!(copies[1]["variant"], copies[2]["variant"]);
    assert_eq!(copies[0]["revision"], git(&a, &["rev-parse", "HEAD"], 0));
    assert_eq!(group["coupling"].as_array().unwrap().len(), 1);
    assert_eq!(group["coupling"][0]["copies"], 2);
}

#[test]
fn coupling_counts_joint_function_edits_not_shared_file_touches() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path();
    git(repo, &["init", "-q"], 0);
    let implementation = |name: &str, change: u64| {
        let steps = "total = adjust(total, input, 42)\n".repeat(6);
        format!(
            "func {name}(input int) int {{
            total := initial(input)
            {steps}
            return total + {change}
        }}"
        )
    };
    let mut shared = vec![];
    for (day, a, b) in [
        (8, 0, 0),
        (7, 1, 1),
        (6, 2, 2),
        (5, 3, 3),
        (4, 4, 3),
        (3, 3, 3),
        (2, 3, 3),
    ] {
        let left = implementation("left", a);
        let right = implementation("right", b);
        fs::write(
            repo.join("both.go"),
            format!("package p\n{left}\n{right}\nfunc other() int {{ return {day} }}\n"),
        )
        .unwrap();
        git(repo, &["add", "."], 0);
        git(repo, &["commit", "-qm", "fixture"], day);
        if (5..=7).contains(&day) {
            shared.push(git(repo, &["rev-parse", "HEAD"], 0));
        }
    }
    let result = report(repo, "duplicates");
    let group = &result["groups"][0];
    assert_eq!(group["kind"], "exact");
    assert_eq!(group["locations"][0]["start"], 2);
    let coupling = &group["coupling"][0];
    assert_eq!(coupling["any_changed"], 5);
    assert_eq!(coupling["shared_days"], 3);
    assert!(coupling["review"]["acceptance"].is_string());
    shared.sort();
    assert_eq!(coupling["all_changed"], serde_json::json!(shared));
}

#[test]
fn go_renames_preserve_use_order_and_bulk_edits_do_not_trigger_review() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path();
    git(repo, &["init", "-q"], 0);
    for n in 0..=3 {
        let steps = "sum = adjust(sum, value, limit)\n".repeat(7);
        let original = format!(
            "func score(value, limit int) int {{
            sum := {n}
            {steps}
            return sum
        }}"
        );
        let renamed = original
            .replace("score", "compute")
            .replace("sum", "total")
            .replace("value", "input");
        let swapped = original
            .replace("score", "other")
            .replace("adjust(sum, value, limit)", "adjust(sum, limit, value)");
        fs::write(
            repo.join("main.go"),
            format!("package p\n{original}\n{renamed}\n{swapped}\n"),
        )
        .unwrap();
        for file in 0..20 {
            let value = if n == 3 { 1 } else { 0 };
            fs::write(
                repo.join(format!("extra{file}.go")),
                format!("package p\nconst n{file} = {value}\n"),
            )
            .unwrap();
        }
        git(repo, &["add", "."], 0);
        git(repo, &["commit", "-qm", "edit"], 5 - n);
    }
    let result = report(repo, "duplicates");
    let group = &result["groups"][0];
    assert_eq!(group["kind"], "candidate");
    assert_eq!(group["locations"].as_array().unwrap().len(), 2);
    let coupling = &group["coupling"][0];
    assert_eq!(coupling["shared_days"], 2);
    assert!(coupling.get("review").is_none());
}

fn ci_report(repo: &Path, file: &str, rev: &str, runs: Value) -> String {
    let path = repo.join(file);
    let report = serde_json::json!({
        "version": 1, "revision": git(repo, &["rev-parse", rev], 0), "runs": runs
    });
    fs::write(&path, report.to_string()).unwrap();
    path.into_os_string().into_string().unwrap()
}

#[test]
fn regression_limits_are_explicit_and_timings_keep_missing_values_distinct_from_zero() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path();
    let db = repo.join("unused.sqlite3");
    seed(repo);
    let base = ci_report(
        repo,
        "old.json",
        "HEAD~1",
        serde_json::json!([{
            "platform":"linux", "toolchain":"rustc 1", "profile":"release", "status":"passed",
            "binary_bytes":{"cli":1000,"gui":100}, "test_duration_ms":150,
            "tests_ms":{"b":0,"a":120}
        }]),
    );
    let now = ci_report(
        repo,
        "new.json",
        "HEAD",
        serde_json::json!([{
            "platform":"linux", "toolchain":"rustc 1", "profile":"release", "status":"passed",
            "binary_bytes":{"cli":1250,"gui":75}, "test_duration_ms":200,
            "tests_ms":{"a":75,"c":50,"b":75}
        }]),
    );
    let args = [
        "regressions",
        repo.to_str().unwrap(),
        &now,
        "--baseline",
        &base,
        "--json",
        "--check",
    ];
    let report: Value = serde_json::from_str(&cli(&db, &args)).unwrap();
    assert_eq!(report["regressions"], 0);
    assert_eq!(report["incomplete"], false);
    let row = &report["matrix"][0];
    assert_eq!(row["binary_bytes"]["gui"]["delta"], -25);
    assert_eq!(row["binary_bytes"]["cli"]["percent"], 25.0);
    assert_eq!(row["test_duration_ms"]["delta"], 50);
    assert_eq!(row["tests"][0]["name"], "a");
    assert_eq!(row["tests"][0]["duration_ms"]["delta"], -45);
    assert_eq!(row["tests"][1]["name"], "b");
    assert_eq!(row["tests"][1]["duration_ms"]["delta"], 75);
    assert!(row["tests"][1]["duration_ms"]["percent"].is_null());
    assert!(row["tests"][2]["duration_ms"]["delta"].is_null());
    let mut limited = args.to_vec();
    limited.extend(["--max-byte-growth", "250", "--max-duration-growth-ms", "50"]);
    cli(&db, &limited);
    let limited = [
        &args[..],
        &["--max-byte-growth", "249", "--max-duration-growth-ms", "49"],
    ]
    .concat();
    let result = run(&db, &limited);
    assert!(!result.status.success());
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["regressions"], 2);
    assert!(report["matrix"][0]["reviews"][0]["acceptance"].is_string());
    assert!(!db.exists());
}

#[test]
fn regression_matrix_never_substitutes_another_build_for_a_missing_run() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path();
    let db = repo.join("unused.sqlite3");
    seed(repo);
    let base = ci_report(
        repo,
        "old.json",
        "HEAD~1",
        serde_json::json!([
            {"platform":"linux","toolchain":"go1","profile":"release","status":"passed","binary_bytes":{"app":10}},
            {"platform":"mac","toolchain":"go1","profile":"release","status":"passed"},
            {"platform":"win","toolchain":"go1","profile":"release","status":"passed"}
        ]),
    );
    let now = ci_report(
        repo,
        "new.json",
        "HEAD",
        serde_json::json!([
            {"platform":"win","toolchain":"go1","profile":"release","status":"skipped"},
            {"platform":"mac","toolchain":"go1","profile":"release","status":"failed"},
            {"platform":"linux","toolchain":"go2","profile":"release","status":"passed","binary_bytes":{"app":1000}},
            {"platform":"linux","toolchain":"go1","profile":"debug","status":"passed","binary_bytes":{"app":2000}}
        ]),
    );
    let report: Value = serde_json::from_str(&cli(
        &db,
        &[
            "regressions",
            repo.to_str().unwrap(),
            &now,
            "--baseline",
            &base,
            "--max-byte-growth",
            "0",
            "--json",
        ],
    ))
    .unwrap();
    assert_eq!(report["regressions"], 1);
    assert_eq!(report["incomplete"], true);
    let rows = report["matrix"].as_array().unwrap();
    assert_eq!(rows.len(), 5);
    for row in &rows[..3] {
        assert!(row["binary_bytes"]["app"]["delta"].is_null());
        assert_eq!(row["reviews"], serde_json::json!([]));
    }
    assert_eq!(rows[0]["baseline_status"], "missing");
    assert_eq!(rows[1]["status"], "missing");
    assert_eq!(rows[2]["baseline_status"], "missing");
    assert_eq!(rows[3]["status"], "failed");
    assert_eq!(rows[3]["reviews"][0]["kind"], "compatibility");
    assert_eq!(rows[4]["status"], "skipped");
    assert_eq!(rows[4]["reviews"], serde_json::json!([]));
}

#[test]
fn regression_replays_require_identical_inputs_and_keep_incomplete_checks_red() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path();
    let db = repo.join("unused.sqlite3");
    seed(repo);
    let capture = |file, revision, input: &str, output: &str| {
        ci_report(
            repo,
            file,
            revision,
            serde_json::json!([{
                "platform":"linux","toolchain":"go1","profile":"cli","status":"passed",
                "fixtures":{"status":{"input_sha256":input.repeat(64),"output_sha256":output.repeat(64)}}
            }]),
        )
    };
    let base = capture("old.json", "HEAD~1", "a", "b");
    for (input, output, expected, count, incomplete) in [
        ("a", "b", "matched", 0, false),
        ("a", "c", "changed", 1, false),
        ("b", "c", "different-input", 0, true),
    ] {
        let now = capture("new.json", "HEAD", input, output);
        let result = run(
            &db,
            &[
                "regressions",
                repo.to_str().unwrap(),
                &now,
                "--baseline",
                &base,
                "--json",
                "--check",
            ],
        );
        assert_eq!(result.status.success(), expected == "matched");
        let report: Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(report["regressions"], count);
        assert_eq!(report["incomplete"], incomplete);
        assert_eq!(
            report["matrix"][0]["fixtures"]["status"]["result"],
            expected
        );
    }
}

#[test]
fn ci_history_is_deduplicated_repository_scoped_and_independent_of_source_scans() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path();
    let db = repo.join("history.sqlite3");
    let path = repo.to_str().unwrap();
    seed(repo);
    cli(&db, &["scan", path]);
    let before = cli(&db, &["findings", "--json"]);
    let mut runs = serde_json::json!([
        {"platform":"linux","toolchain":"go1","profile":"release","status":"passed","binary_bytes":{"app":100}},
        {"platform":"mac","toolchain":"go1","profile":"release","status":"skipped"}
    ]);
    let old = ci_report(repo, "old.json", "HEAD~1", runs.clone());
    let save = ["regressions", path, &old, "--save", "--json"];
    let first = cli(&db, &save);
    runs.as_array_mut().unwrap().reverse();
    ci_report(repo, "old.json", "HEAD~1", runs.clone());
    assert_eq!(first, cli(&db, &save));
    runs[1]["binary_bytes"]["app"] = 150.into();
    let now = ci_report(repo, "new.json", "HEAD", runs);
    cli(&db, &["regressions", path, &now, "--save"]);
    fs::remove_file(old).unwrap();
    fs::remove_file(now).unwrap();
    let saved: Value = serde_json::from_str(&cli(
        &db,
        &["regressions", path, "@2", "--baseline", "@1", "--json"],
    ))
    .unwrap();
    assert_eq!(
        saved["baseline_revision"],
        git(repo, &["rev-parse", "HEAD~1"], 0)
    );
    assert_eq!(saved["matrix"][0]["binary_bytes"]["app"]["delta"], 50);
    let history: Value = serde_json::from_str(&cli(&db, &["regressions", path, "--json"])).unwrap();
    assert_eq!(history.as_array().unwrap().len(), 4);
    assert_eq!(history[0]["id"], 2);
    assert_eq!(history[2]["id"], 1);
    assert_eq!(cli(&db, &["findings", "--json"]), before);
    let other = tempfile::tempdir().unwrap();
    git(other.path(), &["init", "-q"], 0);
    assert!(
        !run(&db, &["regressions", other.path().to_str().unwrap(), "@1"])
            .status
            .success()
    );
}

#[test]
fn invalid_ci_evidence_is_rejected_before_registering_the_repository() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path();
    seed(repo);
    let db = repo.join("unused.sqlite3");
    let valid = serde_json::json!({"platform":"linux","toolchain":"rust","profile":"release","status":"passed"});
    let file = repo.join("invalid.json");
    let head = git(repo, &["rev-parse", "HEAD"], 0);
    let blob = git(repo, &["rev-parse", "HEAD:lib.rs"], 0);
    let repeated = r#"{"version":1,"revision":"REV","runs":[{"platform":"linux","toolchain":"rust",
        "profile":"release","status":"passed","tests_ms":{"same":99,"same":0}}]}"#;
    fs::write(&file, repeated.replace("REV", &head)).unwrap();
    let result = run(
        &db,
        &[
            "regressions",
            repo.to_str().unwrap(),
            file.to_str().unwrap(),
            "--save",
        ],
    );
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("Duplicate CI measurement"));
    for (rev, runs) in [
        ("HEAD", serde_json::json!([valid])),
        (blob.as_str(), serde_json::json!([valid])),
        (&head, serde_json::json!([valid, valid])),
        (
            &head,
            serde_json::json!([{"platform":"linux","toolchain":"rust","profile":"release","status":"failed","test_duration_ms":500}]),
        ),
        (
            &head,
            serde_json::json!([{"platform":"linux","toolchain":"rust","profile":"release","status":"passed","fixtures":{"bad":{"input_sha256":"abc","output_sha256":"abc"}}}]),
        ),
    ] {
        fs::write(
            &file,
            serde_json::json!({"revision":rev,"version":1,"runs":runs}).to_string(),
        )
        .unwrap();
        assert!(
            !run(
                &db,
                &[
                    "regressions",
                    repo.to_str().unwrap(),
                    file.to_str().unwrap(),
                    "--save"
                ]
            )
            .status
            .success()
        );
        assert!(!db.exists());
    }
}
