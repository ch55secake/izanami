use crate::Result;
use crate::report::{self, Finding, Report, Results};
use crate::repository::{git, revision};
use rusqlite::{Connection, TransactionBehavior, params};
use serde::Serialize;
use std::env;
use std::path::PathBuf;

pub struct Backlog(Connection);

pub struct Repository {
    id: i64,
    pub root: String,
    common_dir: String,
    latest_scan: Option<i64>,
}

#[derive(Serialize)]
struct Entry {
    id: i64,
    repository: String,
    revision: String,
    checked_at: String,
    window_days: i64,
    partial: bool,
    active: bool,
    stale: bool,
    dismissal: Option<String>,
    #[serde(flatten)]
    evidence: Finding,
}

#[derive(Serialize)]
struct Occurrence {
    revision: String,
    checked_at: String,
    evidence: Finding,
}

pub fn open() -> Result<Backlog> {
    let path = if let Some(path) = env::var_os("IZANAMI_DB") {
        PathBuf::from(path)
    } else {
        let data = env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")))
            .ok_or("Set IZANAMI_DB or HOME to store the backlog")?;
        data.join("izanami/backlog.sqlite3")
    };
    if path.as_os_str().is_empty() {
        return Err("IZANAMI_DB must point to a database file".into());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let db = Connection::open(path)?;
    db.execute_batch("PRAGMA foreign_keys = ON;")?;
    db.execute_batch(include_str!("schema.sql"))?;
    Ok(Backlog(db))
}

fn root_paths(path: &str) -> Result<(String, String)> {
    fn canonical(path: &str) -> Result<String> {
        std::fs::canonicalize(path)?
            .into_os_string()
            .into_string()
            .map_err(|_| "Repository root must be UTF-8".into())
    }
    let root = canonical(path)?;
    let top = String::from_utf8(git(&root, &["rev-parse", "--show-toplevel"])?)?;
    if root != canonical(top.strip_suffix('\n').unwrap_or(&top))? {
        return Err("Select the root of a Git working tree, not a subdirectory".into());
    }
    let common = String::from_utf8(git(
        &root,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?)?;
    Ok((
        root,
        canonical(common.strip_suffix('\n').unwrap_or(&common))?,
    ))
}

impl Backlog {
    pub fn register(&self, path: &str) -> Result<Repository> {
        let (root, common_dir) = root_paths(path)?;
        let (id, latest_scan) = self
            .0
            .query_row(
                "INSERT INTO repositories(root, common_dir) VALUES (?1, ?2)
             ON CONFLICT(common_dir) DO UPDATE SET enabled=1, root=excluded.root
             WHERE repositories.root=excluded.root OR NOT repositories.enabled
             RETURNING id, latest_scan",
                params![root, common_dir],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(|e| {
                if matches!(e, rusqlite::Error::QueryReturnedNoRows) {
                    "Another worktree of this repository is already registered".to_string()
                } else {
                    e.to_string()
                }
            })?;
        Ok(Repository {
            id,
            root,
            common_dir,
            latest_scan,
        })
    }

    pub fn remove(&self, id: i64) -> Result<()> {
        if self.0.execute(
            "UPDATE repositories SET enabled=0 WHERE id=? AND enabled",
            [id],
        )? == 0
        {
            return Err("Unknown repository ID".into());
        }
        println!("Stopped tracking repository {id}");
        Ok(())
    }

    fn roots(&self) -> Result<Vec<Repository>> {
        let mut query = self.0.prepare("SELECT id, root, common_dir, latest_scan FROM repositories WHERE enabled ORDER BY root")?;
        let rows = query.query_map([], |r| {
            Ok(Repository {
                id: r.get(0)?,
                root: r.get(1)?,
                common_dir: r.get(2)?,
                latest_scan: r.get(3)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn repositories(&self) -> Result<()> {
        for repo in self.roots()? {
            let status: String = match repo.latest_scan {
                Some(scan) => self.0.query_row(
                    "SELECT revision || '  ' || checked_at || ' UTC' FROM scans WHERE id=?",
                    [scan],
                    |row| row.get(0),
                )?,
                None => "not scanned".into(),
            };
            println!("{}  {}  {status}", repo.id, repo.root);
        }
        Ok(())
    }

    pub fn scan(&mut self, path: Option<&str>) -> Result<()> {
        let roots = match path {
            Some(path) => vec![self.register(path)?],
            None => self.roots()?,
        };
        if roots.is_empty() {
            return Err(
                "No registered repositories. Run `izanami scan <repository>` first.".into(),
            );
        }
        let mut failed = 0;
        for repo in roots {
            if let Err(error) = self.scan_one(&repo) {
                eprintln!("{}: {error}", repo.root);
                failed += 1;
            }
        }
        if failed > 0 {
            return Err(format!("{failed} repositories failed to scan").into());
        }
        Ok(())
    }

    fn scan_one(&mut self, repo: &Repository) -> Result<()> {
        let (root, common) = root_paths(&repo.root)?;
        if root != repo.root || common != repo.common_dir {
            return Err("Registered working tree changed location".into());
        }
        let head = revision(&root)?;
        let report = report::scan(&root, &head, true)?;
        if revision(&root)? != head {
            return Err("HEAD moved during analysis; retry the scan".into());
        }
        self.save(repo, report)
    }

    fn save(&mut self, repo: &Repository, report: Report) -> Result<()> {
        // A rolling history window can change results even at the same HEAD.
        let digest = blake3::hash(&serde_json::to_vec(&report)?);
        let Results::Findings {
            window_days,
            shallow,
            skipped_versions,
            findings,
        } = report.results
        else {
            return Err("Expected a findings report".into());
        };
        let partial = shallow || skipped_versions > 0 || !report.skipped_files.is_empty();
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (latest, previous): (Option<i64>, Option<Vec<u8>>) = tx.query_row(
            "SELECT latest_scan, digest FROM repositories r LEFT JOIN scans s ON s.id=r.latest_scan
             WHERE r.id=?1 AND r.enabled AND r.root=?2",
            params![repo.id, repo.root],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        if latest != repo.latest_scan {
            return Err("Another scan finished first; retry the scan".into());
        }
        if previous.as_deref() == Some(digest.as_bytes()) {
            tx.execute(
                "UPDATE scans SET checked_at=CURRENT_TIMESTAMP WHERE id=?",
                [latest],
            )?;
        } else {
            tx.execute(
                "INSERT INTO scans(repository, revision, digest, window_days, shallow, skipped_files, skipped_versions)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![repo.id, report.revision, digest.as_bytes().as_slice(), window_days,
                        shallow, serde_json::to_string(&report.skipped_files)?, i64::try_from(skipped_versions)?],
            )?;
            let scan = tx.last_insert_rowid();
            for finding in &findings {
                let id: i64 = tx.query_row(
                    "INSERT INTO findings(repository, rule, path, symbol, last_seen)
                     VALUES (?1, 'function-hotspot', ?2, ?3, ?4)
                     ON CONFLICT(repository, rule, path, symbol)
                     DO UPDATE SET last_seen=excluded.last_seen, active=1 RETURNING id",
                    params![
                        repo.id,
                        finding.subject.path,
                        finding.subject.function.name,
                        scan
                    ],
                    |row| row.get(0),
                )?;
                tx.execute(
                    "INSERT INTO occurrences(finding, scan, evidence) VALUES (?1, ?2, ?3)",
                    params![id, scan, serde_json::to_string(finding)?],
                )?;
            }
            // Absence from a partial scan is not evidence of resolution.
            if !partial {
                tx.execute(
                    "UPDATE findings SET active=0 WHERE repository=?1 AND last_seen<>?2",
                    params![repo.id, scan],
                )?;
            }
            tx.execute(
                "UPDATE repositories SET latest_scan=?1 WHERE id=?2",
                params![scan, repo.id],
            )?;
        }
        tx.commit()?;
        let status = if partial {
            " (partial; previous findings retained)"
        } else {
            ""
        };
        println!(
            "{}  {}  {} detected{status}",
            repo.root,
            report.revision,
            findings.len()
        );
        Ok(())
    }

    fn entries(&self, id: Option<i64>, all: bool) -> Result<Vec<Entry>> {
        let mut stmt = self.0.prepare(
            "SELECT f.id, r.root, s.revision, s.checked_at, f.active, f.active AND f.last_seen<>r.latest_scan,
                    f.dismissal, o.evidence, s.window_days, s.shallow OR s.skipped_versions>0 OR s.skipped_files<>'[]'
             FROM findings f JOIN repositories r ON r.id=f.repository
             JOIN scans s ON s.id=f.last_seen
             JOIN occurrences o ON o.finding=f.id AND o.scan=s.id
             WHERE f.id=?1 OR (?1 IS NULL AND r.enabled AND f.active AND (?2 OR f.dismissal IS NULL))
             ORDER BY r.root, f.id")?;
        let mut rows = stmt.query(params![id, all])?;
        let mut entries = vec![];
        while let Some(row) = rows.next()? {
            entries.push(Entry {
                id: row.get(0)?,
                repository: row.get(1)?,
                revision: row.get(2)?,
                checked_at: row.get(3)?,
                active: row.get(4)?,
                stale: row.get(5)?,
                dismissal: row.get(6)?,
                evidence: serde_json::from_str(row.get_ref(7)?.as_str()?)?,
                window_days: row.get(8)?,
                partial: row.get(9)?,
            });
        }
        entries.sort_by_key(|entry| entry.evidence.rank());
        Ok(entries)
    }

    pub fn list(&self, all: bool, json: bool) -> Result<()> {
        let entries = self.entries(None, all)?;
        if json {
            println!("{}", serde_json::to_string_pretty(&entries)?);
        } else {
            println!("{} saved findings", entries.len());
            for entry in &entries {
                entry.print();
            }
        }
        Ok(())
    }

    pub fn show(&self, id: i64, json: bool) -> Result<()> {
        let entry = self
            .entries(Some(id), true)?
            .pop()
            .ok_or("Unknown finding ID")?;
        let mut query = self.0.prepare(
            "SELECT s.revision, s.checked_at, o.evidence FROM occurrences o JOIN scans s ON s.id=o.scan
             WHERE o.finding=? ORDER BY s.id DESC")?;
        let mut rows = query.query([id])?;
        let mut history = Vec::new();
        while let Some(row) = rows.next()? {
            history.push(Occurrence {
                revision: row.get(0)?,
                checked_at: row.get(1)?,
                evidence: serde_json::from_str(row.get_ref(2)?.as_str()?)?,
            });
        }
        if json {
            println!(
                "{}",
                serde_json::to_string_pretty(
                    &serde_json::json!({"finding":entry,"history":history})
                )?
            );
        } else {
            entry.print();
            let f = &entry.evidence;
            println!(
                "{} confidence. {}\n{}\nAcceptance: {}\nUncertainty: {}",
                f.confidence, f.reason, f.suggestion, f.acceptance, f.uncertainty
            );
            let commits: Vec<_> = f.commits.iter().take(5).map(|id| &id[..8]).collect();
            println!(
                "Recent commits: {} (use --json for all evidence)",
                commits.join(" ")
            );
            for item in history {
                println!(
                    "Detected {} UTC  {}  cognitive {}, {} edits",
                    item.checked_at,
                    item.revision,
                    item.evidence.subject.function.metrics.cognitive,
                    item.evidence.commits.len()
                );
            }
        }
        Ok(())
    }

    pub fn review(&self, id: i64, reason: Option<&str>) -> Result<()> {
        if reason == Some("") {
            return Err("Give a reason for dismissal".into());
        }
        if self.0.execute(
            "UPDATE findings SET dismissal=?1 WHERE id=?2",
            params![reason, id],
        )? == 0
        {
            return Err("Unknown finding ID".into());
        }
        println!("Finding {id}: {}", reason.unwrap_or("dismissal removed"));
        Ok(())
    }
}

impl Entry {
    fn print(&self) {
        let f = &self.evidence;
        let subject = &f.subject.function;
        println!(
            "#{} [{}] {} @ {}  {}  {:?}:{}–{}  ({} edits, {} days, cognitive {})",
            self.id,
            f.priority,
            self.repository,
            &self.revision[..8],
            subject.name,
            f.subject.path,
            subject.start,
            subject.end,
            f.commits.len(),
            f.active_days,
            subject.metrics.cognitive
        );
        if !self.active {
            println!("  No longer detected");
        } else if self.stale {
            println!("  Last observed before an incomplete scan");
        } else if self.partial {
            println!("  Incomplete scan; evidence may be limited");
        }
        if let Some(reason) = &self.dismissal {
            println!("  Dismissed: {reason}");
        }
    }
}
