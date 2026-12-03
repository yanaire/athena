//! A local FTS5 corpus per authorized project, with one searchable row per claim.
//! Citation and claim identifiers are supplied by the caller. Each source digest
//! identifies the original evidence bytes, independent of edits to the paper.
use crate::{blob_store::validate_id, files, sql_error, Result};
use athena_core::EngineError;
use rusqlite::{params, Connection, OpenFlags, TransactionBehavior};
use sha2::{Digest, Sha256};
use std::{fs, io, path::Path, time::Duration};

const APP_ID: i64 = 0x41544549; // ATEI
const SCHEMA: &str = "
    PRAGMA application_id=0x41544549;
    PRAGMA user_version=1;
    CREATE TABLE owner(project TEXT PRIMARY KEY) STRICT;
    CREATE TABLE papers(id INTEGER PRIMARY KEY, citation TEXT NOT NULL UNIQUE) STRICT;
    CREATE TABLE claims(
        id INTEGER PRIMARY KEY, paper INTEGER NOT NULL REFERENCES papers(id),
        claim_key TEXT NOT NULL, locator TEXT NOT NULL,
        sha256 BLOB NOT NULL CHECK(length(sha256)=32), UNIQUE(paper, claim_key)
    ) STRICT;
    CREATE VIRTUAL TABLE evidence USING fts5(title, abstract_text, body);
";

fn invalid(message: &str) -> EngineError {
    EngineError::new("invalid_evidence_index", message)
}

#[derive(Clone, Debug)]
pub struct EvidenceClaim {
    pub key: String,
    pub text: String,
    pub locator: String,
    pub source_sha256: [u8; 32],
}

#[derive(Clone, Debug)]
pub struct EvidencePaper {
    pub citation: String,
    pub title: String,
    pub abstract_text: String,
    pub claims: Vec<EvidenceClaim>,
}

#[derive(Debug)]
pub struct Hit {
    pub citation: String,
    pub title: String,
    pub claim: EvidenceClaim,
    /// SQLite BM25, in ascending order (smaller is more relevant).
    pub rank: f64,
}

pub struct EvidenceIndex {
    db: Connection,
}

impl EvidenceIndex {
    /// Bind this handle to the host-authorized project. Separate files keep
    /// both matched rows and BM25 document frequencies project-local.
    pub fn open(directory: &Path, project: &str) -> Result<Self> {
        Self::open_with_helper(directory, project, None)
    }

    pub fn open_with_helper(
        directory: &Path,
        project: &str,
        windows_acl_helper: Option<&Path>,
    ) -> Result<Self> {
        validate_id(project)?;
        let path_error = |_| invalid("Cannot access the private evidence index.");
        let directory = files::private_directory(
            &std::path::absolute(directory).map_err(path_error)?,
            true,
            windows_acl_helper,
        )?;
        let path = directory.join(format!("evidence-{:x}.sqlite", Sha256::digest(project)));
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW;
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let stage = tempfile::NamedTempFile::new_in(&directory).map_err(path_error)?;
                files::protect_temporary(stage.path(), windows_acl_helper)?;
                let mut db = Connection::open_with_flags(stage.path(), flags).map_err(sql_error)?;
                let tx = db.transaction().map_err(sql_error)?;
                tx.execute_batch(SCHEMA).map_err(sql_error)?;
                tx.execute("INSERT INTO owner VALUES (?1)", [project])
                    .map_err(sql_error)?;
                tx.commit().map_err(sql_error)?;
                db.close().map_err(|(_, e)| sql_error(e))?;
                match stage.persist_noclobber(&path) {
                    Ok(_) => (),
                    Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => (),
                    Err(e) => return Err(path_error(e.error)),
                }
            }
            Err(e) => return Err(path_error(e)),
            Ok(_) => (),
        }
        files::validate_file(&path, windows_acl_helper)?;
        let db = Connection::open_with_flags(path, flags).map_err(sql_error)?;
        db.busy_timeout(Duration::from_secs(5)).map_err(sql_error)?;
        db.execute_batch("PRAGMA foreign_keys=ON; PRAGMA trusted_schema=OFF;")
            .map_err(sql_error)?;
        let identity: (i64, i64, String) = db.query_row(
            "SELECT application_id,user_version,project FROM pragma_application_id,pragma_user_version,owner", [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        ).map_err(sql_error)?;
        if identity.0 != APP_ID || identity.1 != 1 || identity.2 != project {
            return Err(invalid("Unexpected evidence index owner or schema."));
        }
        Ok(Self { db })
    }

    /// Atomically replace the cited papers' postings and provenance. An empty
    /// claim list retracts all evidence for that paper. A retry is idempotent.
    pub fn upsert(&mut self, papers: &[EvidencePaper]) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error)?;
        for paper in papers {
            if paper.citation.trim().is_empty() {
                return Err(invalid("A citation identifier is required."));
            }
            tx.prepare_cached(
                "INSERT INTO papers(citation) VALUES(?) ON CONFLICT(citation) DO NOTHING",
            )
            .and_then(|mut s| s.execute([&paper.citation]))
            .map_err(sql_error)?;
            let id: i64 = tx
                .prepare_cached("SELECT id FROM papers WHERE citation=?")
                .and_then(|mut s| s.query_row([&paper.citation], |r| r.get(0)))
                .map_err(sql_error)?;
            tx.prepare_cached(
                "DELETE FROM evidence WHERE rowid IN (SELECT id FROM claims WHERE paper=?)",
            )
            .and_then(|mut s| s.execute([id]))
            .map_err(sql_error)?;
            tx.prepare_cached("DELETE FROM claims WHERE paper=?")
                .and_then(|mut s| s.execute([id]))
                .map_err(sql_error)?;
            let mut claim_row = tx.prepare_cached(
                "INSERT INTO claims(paper,claim_key,locator,sha256) VALUES(?1,?2,?3,?4) RETURNING id",
            ).map_err(sql_error)?;
            let mut posting = tx
                .prepare_cached(
                    "INSERT INTO evidence(rowid,title,abstract_text,body) VALUES(?1,?2,?3,?4)",
                )
                .map_err(sql_error)?;
            for claim in &paper.claims {
                if claim.key.trim().is_empty()
                    || claim.locator.trim().is_empty()
                    || claim.text.trim().is_empty()
                {
                    return Err(invalid(
                        "Each claim requires an identifier, text and a source locator.",
                    ));
                }
                let row: i64 = claim_row
                    .query_row(
                        params![id, claim.key, claim.locator, claim.source_sha256],
                        |r| r.get(0),
                    )
                    .map_err(sql_error)?;
                posting
                    .execute(params![row, paper.title, paper.abstract_text, claim.text])
                    .map_err(sql_error)?;
            }
        }
        tx.commit().map_err(sql_error)
    }

    /// Conjunctive literal terms. FTS operators and punctuation in user input
    /// have no query-language meaning. Ties are resolved by posting row ID.
    pub fn search(&self, query: &str, limit: u32) -> Result<Vec<Hit>> {
        if query.len() > 2048 || !(1..=1024).contains(&limit) {
            return Err(invalid("Query or result limit out of bounds."));
        }
        let terms: Vec<_> = query
            .split(|c: char| !c.is_alphanumeric())
            .filter(|s| !s.is_empty())
            .map(|s| format!("\"{s}\""))
            .collect();
        if terms.is_empty() || terms.len() > 64 {
            return Err(invalid("Expected 1 to 64 search terms."));
        }
        let mut stmt = self
            .db
            .prepare_cached(
                "WITH hits AS MATERIALIZED (
                SELECT rowid,rank FROM evidence WHERE evidence MATCH ?1 ORDER BY rank,rowid LIMIT ?2
             )
             SELECT p.citation,e.title,c.claim_key,e.body,c.locator,c.sha256,h.rank
             FROM hits h JOIN claims c ON c.id=h.rowid JOIN papers p ON p.id=c.paper
             JOIN evidence e ON e.rowid=h.rowid ORDER BY h.rank,h.rowid",
            )
            .map_err(sql_error)?;
        let rows = stmt
            .query_map(params![terms.join(" AND "), limit], |r| {
                Ok(Hit {
                    citation: r.get(0)?,
                    title: r.get(1)?,
                    claim: EvidenceClaim {
                        key: r.get(2)?,
                        text: r.get(3)?,
                        locator: r.get(4)?,
                        source_sha256: r.get(5)?,
                    },
                    rank: r.get(6)?,
                })
            })
            .map_err(sql_error)?;
        rows.collect::<rusqlite::Result<_>>().map_err(sql_error)
    }
}
