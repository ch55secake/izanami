CREATE TABLE IF NOT EXISTS repositories (
    id INTEGER PRIMARY KEY,
    root TEXT NOT NULL UNIQUE,
    common_dir TEXT NOT NULL UNIQUE,
    enabled INTEGER NOT NULL DEFAULT 1,
    latest_scan INTEGER REFERENCES scans(id)
);

CREATE TABLE IF NOT EXISTS scans (
    id INTEGER PRIMARY KEY,
    repository INTEGER NOT NULL REFERENCES repositories(id),
    revision TEXT NOT NULL,
    checked_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    digest BLOB NOT NULL,
    window_days INTEGER NOT NULL,
    shallow INTEGER NOT NULL,
    skipped_files TEXT NOT NULL,
    skipped_versions INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS scans_by_repository ON scans(repository, id);

-- Imports have independent coverage and never replace the latest source scan.
CREATE TABLE IF NOT EXISTS dependency_imports (
    scan INTEGER PRIMARY KEY REFERENCES scans(id),
    repository INTEGER NOT NULL REFERENCES repositories(id),
    context TEXT NOT NULL,
    complete INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS imports_by_context ON dependency_imports(repository, context, scan);

-- Historical CI evidence does not describe the current source scan.
CREATE TABLE IF NOT EXISTS ci_reports (
    id INTEGER PRIMARY KEY,
    repository INTEGER NOT NULL REFERENCES repositories(id),
    digest BLOB NOT NULL,
    payload TEXT NOT NULL,
    UNIQUE (repository, digest)
);

CREATE TABLE IF NOT EXISTS findings (
    id INTEGER PRIMARY KEY,
    repository INTEGER NOT NULL REFERENCES repositories(id),
    rule TEXT NOT NULL,
    path TEXT NOT NULL,
    symbol TEXT NOT NULL,
    dismissal TEXT,
    active INTEGER NOT NULL DEFAULT 1,
    last_seen INTEGER NOT NULL REFERENCES scans(id),
    UNIQUE (repository, rule, path, symbol)
);

CREATE TABLE IF NOT EXISTS occurrences (
    finding INTEGER NOT NULL REFERENCES findings(id),
    scan INTEGER NOT NULL REFERENCES scans(id),
    evidence TEXT NOT NULL,
    PRIMARY KEY (finding, scan)
);
CREATE INDEX IF NOT EXISTS occurrences_by_scan ON occurrences(scan);

-- Disposable, shared across repositories. No source text or scan state.
CREATE TABLE IF NOT EXISTS blob_cache (
    oid TEXT NOT NULL,
    language TEXT NOT NULL,
    version BLOB NOT NULL,
    payload BLOB NOT NULL,
    UNIQUE (oid, language)
);
