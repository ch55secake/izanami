use crate::Result;
use crate::repository::Blobs;
use crate::source::{self, Function, Language, Pass, Summary};
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::HashMap;
use tree_sitter::Parser;

// Conservative invalidation: the parser/grammar versions live in Cargo.lock
// and all rules for producing a blob summary live in source.rs.
const INPUTS: &str = concat!(include_str!("../Cargo.lock"), include_str!("source.rs"));
const MAX_ENTRIES: i64 = 20_000;
const BATCH_SIZE: usize = 128;
const MAX_PAYLOAD: usize = 256 * 1024;

#[derive(Default)]
pub struct Stats {
    pub hits: usize,
    pub parses: usize,
}

pub struct Analysis<'a> {
    pub repo: &'a str,
    blobs: Blobs,
    parser: Parser,
    db: Option<&'a Connection>,
    version: blake3::Hash,
    pending: HashMap<(Language, String), Vec<u8>>,
    stats: Stats,
}

impl<'a> Analysis<'a> {
    pub fn open(repo: &'a str, db: Option<&'a Connection>) -> Result<Self> {
        Ok(Self {
            repo,
            blobs: Blobs::open(repo)?,
            parser: Parser::new(),
            db,
            version: blake3::hash(INPUTS.as_bytes()),
            pending: HashMap::new(),
            stats: Stats::default(),
        })
    }

    pub fn measurements(&mut self, id: &str, language: Language) -> Result<Option<Vec<Function>>> {
        let pass = if self.db.is_some() {
            Pass::MeasurementsAndHashes
        } else {
            Pass::Measurements
        };
        Ok(self
            .summary(id, language, pass)?
            .and_then(|s| s.measurements))
    }

    pub fn fingerprints(
        &mut self,
        id: &str,
        language: Language,
        names: &[&str],
    ) -> Result<Option<Vec<Option<[u8; 32]>>>> {
        // Future candidates can differ even if the historical blob is unchanged.
        let pass = if self.db.is_some() {
            Pass::AllHashes
        } else {
            Pass::SelectedHashes(names)
        };
        Ok(self.summary(id, language, pass)?.map(|s| s.hashes(names)))
    }

    fn summary(&mut self, id: &str, language: Language, pass: Pass) -> Result<Option<Summary>> {
        let key = (language, id.to_owned());
        if let Some(db) = self.db {
            let cached = if let Some(bytes) = self.pending.get(&key) {
                serde_json::from_slice::<Summary>(bytes).ok()
            } else {
                db.prepare_cached(
                    "SELECT payload FROM blob_cache WHERE oid=?1 AND language=?2 AND version=?3",
                )?
                .query_row(
                    params![id, language.name(), self.version.as_bytes().as_slice()],
                    |row| {
                        Ok(row
                            .get_ref(0)?
                            .as_blob()
                            .ok()
                            .and_then(|bytes| serde_json::from_slice(bytes).ok()))
                    },
                )
                .optional()?
                .flatten()
            };
            // A historical-only entry must be upgraded if it becomes HEAD.
            if let Some(summary) = cached
                && (matches!(pass, Pass::AllHashes) || summary.measurements.is_some())
            {
                self.stats.hits += 1;
                return Ok(Some(summary));
            }
        }

        self.stats.parses += 1;
        let bytes = self.blobs.read(id)?;
        let summary = source::summarize(&mut self.parser, language, &bytes, pass);
        if self.db.is_some()
            && let Some(value) = &summary
        {
            let bytes = serde_json::to_vec(value)?;
            if bytes.len() <= MAX_PAYLOAD {
                self.pending.insert(key, bytes);
                if self.pending.len() >= BATCH_SIZE {
                    self.flush()?;
                }
            }
        }
        Ok(summary)
    }

    // Never hold a SQLite write lock while walking Git history or parsing.
    // Entries are immutable facts, independent of whether the scan is saved.
    fn flush(&mut self) -> Result<()> {
        let Some(db) = self.db else { return Ok(()) };
        if self.pending.is_empty() {
            return Ok(());
        }
        let tx = db.unchecked_transaction()?;
        {
            let mut insert = tx.prepare(
                "INSERT OR REPLACE INTO blob_cache(oid, language, version, payload)
                 VALUES (?1, ?2, ?3, ?4)",
            )?;
            for ((language, id), bytes) in self.pending.drain() {
                insert.execute(params![
                    id,
                    language.name(),
                    self.version.as_bytes().as_slice(),
                    bytes
                ])?;
            }
        }
        tx.execute(
            "DELETE FROM blob_cache WHERE rowid <=
             (SELECT rowid FROM blob_cache ORDER BY rowid DESC LIMIT 1 OFFSET ?1)",
            [MAX_ENTRIES],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn finish(mut self) -> Result<Stats> {
        self.flush()?;
        Ok(self.stats)
    }
}
