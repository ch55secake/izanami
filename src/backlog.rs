use crate::Result;
use crate::analysis::{Analysis, Stats};
use crate::dependencies::{Dependency, Import};
use crate::report::{self, Finding, Report, Results};
use crate::repository::{revision, root_paths};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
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
    rule: String,
    repository: String,
    revision: String,
    checked_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    window_days: Option<i64>,
    partial: bool,
    active: bool,
    stale: bool,
    dismissal: Option<String>,
    #[serde(flatten)]
    evidence: Evidence,
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum Evidence {
    Hotspot(Finding),
    Dependency(Dependency),
}

#[derive(Serialize)]
struct Occurrence {
    revision: String,
    checked_at: String,
    evidence: Evidence,
}

fn record(
    tx: &Transaction,
    repository: i64,
    scan: i64,
    rule: &str,
    path: &str,
    symbol: &str,
    evidence: &impl Serialize,
) -> Result<()> {
    let id: i64 = tx.query_row(
        "INSERT INTO findings(repository, rule, path, symbol, last_seen)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(repository, rule, path, symbol)
         DO UPDATE SET last_seen=excluded.last_seen, active=1 RETURNING id",
        params![repository, rule, path, symbol, scan],
        |row| row.get(0),
    )?;
    tx.execute(
        "INSERT INTO occurrences(finding, scan, evidence) VALUES (?1, ?2, ?3)",
        params![id, scan, serde_json::to_string(evidence)?],
    )?;
    Ok(())
}

// Scans and imports have independent coverage, but either can observe a
// different checkout. A return to an older revision needs a fresh snapshot.
fn same_revision(tx: &Transaction, repository: i64, revision: &str) -> Result<bool> {
    Ok(tx.query_row(
        "SELECT revision=?2 FROM scans WHERE repository=?1 ORDER BY id DESC LIMIT 1",
        params![repository, revision],
        |row| row.get(0),
    )?)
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

impl Backlog {
    pub fn save_ci(&self, path: &str, payload: &str) -> Result<i64> {
        let repo = self.register(path)?;
        let digest = blake3::hash(payload.as_bytes());
        Ok(self.0.query_row(
            "INSERT INTO ci_reports(repository, digest, payload) VALUES (?1, ?2, ?3)
             ON CONFLICT(repository, digest) DO UPDATE SET digest=excluded.digest RETURNING id",
            params![repo.id, digest.as_bytes().as_slice(), payload],
            |row| row.get(0),
        )?)
    }

    pub fn ci_history(
        &self,
        path: &str,
        id: Option<i64>,
        mut visit: impl FnMut(i64, &str) -> Result<()>,
    ) -> Result<()> {
        let (root, common) = root_paths(path)?;
        let mut query = self.0.prepare(
            "SELECT c.id, c.payload FROM ci_reports c JOIN repositories r ON r.id=c.repository
             WHERE r.root=?1 AND r.common_dir=?2 AND r.enabled AND (?3 IS NULL OR c.id=?3)
             ORDER BY c.id DESC",
        )?;
        let mut rows = query.query(params![root, common, id])?;
        while let Some(row) = rows.next()? {
            visit(row.get(0)?, row.get_ref(1)?.as_str()?)?;
        }
        Ok(())
    }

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

    pub fn scan(&mut self, path: Option<&str>, cache: bool) -> Result<()> {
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
            if let Err(error) = self.scan_one(&repo, cache) {
                eprintln!("{}: {error}", repo.root);
                failed += 1;
            }
        }
        if failed > 0 {
            return Err(format!("{failed} repositories failed to scan").into());
        }
        Ok(())
    }

    fn scan_one(&mut self, repo: &Repository, cache: bool) -> Result<()> {
        let (root, common) = root_paths(&repo.root)?;
        if root != repo.root || common != repo.common_dir {
            return Err("Registered working tree changed location".into());
        }
        let head = revision(&root)?;
        let mut analysis = Analysis::open(&root, cache.then_some(&self.0))?;
        let report = report::scan(&mut analysis, &head, true)?;
        let stats = analysis.finish()?;
        if revision(&root)? != head {
            return Err("HEAD moved during analysis; retry the scan".into());
        }
        self.save(repo, report, stats)
    }

    fn save(&mut self, repo: &Repository, report: Report, stats: Stats) -> Result<()> {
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
        if previous.as_deref() == Some(digest.as_bytes())
            && same_revision(&tx, repo.id, &report.revision)?
        {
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
                record(
                    &tx,
                    repo.id,
                    scan,
                    "function-hotspot",
                    &finding.subject.path,
                    &finding.subject.function.name,
                    finding,
                )?;
            }
            // Absence from a partial scan is not evidence of resolution.
            if !partial {
                tx.execute(
                    "UPDATE findings SET active=0 WHERE repository=?1 AND last_seen<>?2
                     AND rule='function-hotspot'",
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
            "{}  {}  {} detected{status}  (cache hits: {}, parses: {})",
            repo.root,
            report.revision,
            findings.len(),
            stats.hits,
            stats.parses,
        );
        Ok(())
    }

    pub fn import(&mut self, root: &str, report: &Import) -> Result<()> {
        let context = serde_json::to_string(&report.context)?;
        let digest = blake3::hash(&serde_json::to_vec(report)?);
        if revision(root)? != report.revision {
            return Err("HEAD moved during analysis; retry the import".into());
        }
        let repo = self.register(root)?;
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let previous: Option<(i64, Vec<u8>)> = tx
            .query_row(
                "SELECT scan, digest FROM dependency_imports i JOIN scans s ON s.id=i.scan
             WHERE i.repository=?1 AND i.context=?2 ORDER BY scan DESC LIMIT 1",
                params![repo.id, context],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        if let Some((scan, bytes)) = previous
            && bytes == digest.as_bytes()
            && same_revision(&tx, repo.id, &report.revision)?
        {
            tx.execute(
                "UPDATE scans SET checked_at=CURRENT_TIMESTAMP WHERE id=?",
                [scan],
            )?;
        } else {
            tx.execute(
                "INSERT INTO scans(repository, revision, digest, window_days, shallow, skipped_files, skipped_versions)
                 VALUES (?1, ?2, ?3, 0, 0, '[]', 0)",
                params![repo.id, report.revision, digest.as_bytes().as_slice()],
            )?;
            let scan = tx.last_insert_rowid();
            tx.execute(
                "INSERT INTO dependency_imports(scan, repository, context, complete) VALUES (?1,?2,?3,?4)",
                params![scan, repo.id, context, report.complete],
            )?;
            for dep in report.reviews() {
                let symbol = serde_json::to_string(&(&dep.name, &report.context))?;
                record(
                    &tx,
                    repo.id,
                    scan,
                    "unused-dependency",
                    &dep.path,
                    &symbol,
                    dep,
                )?;
            }
            if report.complete {
                tx.execute(
                    "UPDATE findings SET active=0 WHERE repository=?1 AND rule='unused-dependency'
                     AND last_seen IN (SELECT scan FROM dependency_imports
                                       WHERE repository=?1 AND context=?2 AND scan<>?3)",
                    params![repo.id, context, scan],
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    fn entries(&self, id: Option<i64>, all: bool) -> Result<Vec<Entry>> {
        let mut stmt = self.0.prepare(
            "SELECT f.id, r.root, s.revision, s.checked_at, f.active,
                    f.active AND CASE WHEN i.scan IS NULL THEN f.last_seen<>r.latest_scan
                        ELSE EXISTS (SELECT 1 FROM dependency_imports newer WHERE newer.repository=r.id
                                     AND newer.context=i.context AND newer.scan>s.id)
                          OR s.revision<>(SELECT revision FROM scans WHERE repository=r.id
                                          ORDER BY id DESC LIMIT 1) END,
                    f.dismissal, o.evidence, NULLIF(s.window_days,0),
                    COALESCE(NOT i.complete, s.shallow OR s.skipped_versions>0 OR s.skipped_files<>'[]'), f.rule
             FROM findings f JOIN repositories r ON r.id=f.repository
             JOIN scans s ON s.id=f.last_seen
             LEFT JOIN dependency_imports i ON i.scan=s.id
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
                rule: row.get(10)?,
            });
        }
        entries.sort_by_key(|entry| match &entry.evidence {
            Evidence::Hotspot(f) => f.rank(),
            Evidence::Dependency(_) => Reverse((false, 0, 0, 0)),
        });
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

    fn history(&self, id: i64) -> Result<Vec<Occurrence>> {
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
        Ok(history)
    }

    pub fn show(&self, id: i64, json: bool) -> Result<()> {
        let entry = self
            .entries(Some(id), true)?
            .pop()
            .ok_or("Unknown finding ID")?;
        let history = self.history(id)?;
        if json {
            println!(
                "{}",
                serde_json::to_string_pretty(
                    &serde_json::json!({"finding":entry,"history":history})
                )?
            );
        } else {
            entry.print();
            match &entry.evidence {
                Evidence::Hotspot(f) => {
                    println!(
                        "{} confidence. {}\n{}\nAcceptance: {}\nUncertainty: {}",
                        f.confidence, f.reason, f.suggestion, f.acceptance, f.uncertainty
                    );
                    let commits: Vec<_> = f.commits.iter().take(5).map(|id| &id[..8]).collect();
                    println!(
                        "Recent commits: {} (use --json for all evidence)",
                        commits.join(" ")
                    );
                }
                Evidence::Dependency(d) => d.print_review(),
            }
            for item in history {
                print!("Detected {} UTC  {}  ", item.checked_at, item.revision);
                match item.evidence {
                    Evidence::Hotspot(f) => println!(
                        "cognitive {}, {} edits",
                        f.subject.function.metrics.cognitive,
                        f.commits.len()
                    ),
                    Evidence::Dependency(d) => {
                        println!("{:?}:{}  {}", d.path, d.start, d.context.label())
                    }
                }
            }
        }
        Ok(())
    }

    pub fn review(&self, id: i64, reason: Option<&str>) -> Result<()> {
        if !self.set_dismissal(id, reason, None)? {
            return Err("Unknown finding ID".into());
        }
        println!("Finding {id}: {}", reason.unwrap_or("dismissal removed"));
        Ok(())
    }

    // A scan or import can change the evidence even at the same Git revision.
    // Compare the browser's repository snapshot and decision in the update.
    pub fn set_dismissal(
        &self,
        id: i64,
        reason: Option<&str>,
        expected: Option<(i64, Option<&str>)>,
    ) -> Result<bool> {
        if reason == Some("") {
            return Err("Give a reason for dismissal".into());
        }
        Ok(self.0.execute(
            "UPDATE findings SET dismissal=?1 WHERE id=?2 AND
             (?3 IS NULL OR (active AND dismissal IS ?4 AND
              repository IN (SELECT id FROM repositories WHERE enabled) AND
              ?3=(SELECT max(id) FROM scans WHERE repository=findings.repository)))",
            params![
                reason,
                id,
                expected.map(|(snapshot, _)| snapshot),
                expected.and_then(|(_, prev)| prev)
            ],
        )? == 1)
    }

    pub fn dashboard(&self) -> Result<impl Serialize> {
        #[derive(Serialize)]
        struct Snapshot {
            repositories: Vec<Root>,
            findings: Vec<Entry>,
        }
        #[derive(Serialize)]
        struct Root {
            root: String,
            snapshot: Option<i64>,
            scans: Vec<Scan>,
        }
        #[derive(Serialize)]
        struct Scan {
            revision: String,
            checked_at: String,
            partial: bool,
            hotspots: i64,
        }
        let tx = self.0.unchecked_transaction()?;
        let mut repositories = Vec::new();
        let mut roots = tx.prepare(
            "SELECT id, root, (SELECT max(id) FROM scans WHERE repository=r.id)
             FROM repositories r WHERE enabled ORDER BY root",
        )?;
        // Count observations at each source snapshot, including subsequently
        // dismissed or retired findings. Imports have independent coverage.
        let mut query = tx.prepare(
            "SELECT revision, checked_at, shallow OR skipped_versions>0 OR skipped_files<>'[]',
                    (SELECT count(*) FROM occurrences WHERE scan=s.id)
             FROM scans s WHERE repository=?1 AND window_days>0 ORDER BY id DESC LIMIT 12",
        )?;
        let mut rows = roots.query([])?;
        while let Some(repo) = rows.next()? {
            let scans = query
                .query_map([repo.get::<_, i64>(0)?], |row| {
                    Ok(Scan {
                        revision: row.get(0)?,
                        checked_at: row.get(1)?,
                        partial: row.get(2)?,
                        hotspots: row.get(3)?,
                    })
                })?
                .collect::<rusqlite::Result<_>>()?;
            repositories.push(Root {
                root: repo.get(1)?,
                snapshot: repo.get(2)?,
                scans,
            });
        }
        let findings = self.entries(None, true)?;
        Ok(Snapshot {
            repositories,
            findings,
        })
    }

    pub fn dashboard_history(&self, id: i64) -> Result<Option<impl Serialize>> {
        let tx = self.0.unchecked_transaction()?;
        let visible: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM findings f JOIN repositories r ON f.repository=r.id
                           WHERE f.id=?1 AND r.enabled AND f.active)",
            [id],
            |row| row.get(0),
        )?;
        let history = visible.then(|| self.history(id)).transpose()?;
        tx.commit()?;
        Ok(history)
    }
}

impl Entry {
    fn print(&self) {
        match &self.evidence {
            Evidence::Hotspot(f) => {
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
            }
            Evidence::Dependency(d) => println!(
                "#{} [{}] {} @ {}  Review {} in {}  {:?}:{}  ({})",
                self.id,
                d.priority().unwrap_or("observation"),
                self.repository,
                &self.revision[..8],
                d.name,
                d.package,
                d.path,
                d.start,
                d.context.label()
            ),
        }
        if !self.active {
            println!("  No longer detected");
        } else if self.stale && matches!(self.evidence, Evidence::Dependency(_)) {
            println!("  Previous dependency evidence; refresh the report");
        } else if self.stale {
            println!("  Last observed before an incomplete scan");
        } else if self.partial && matches!(self.evidence, Evidence::Dependency(_)) {
            println!("  Partial dependency report");
        } else if self.partial {
            println!("  Incomplete scan; evidence may be limited");
        }
        if let Some(reason) = &self.dismissal {
            println!("  Dismissed: {reason}");
        }
    }
}
