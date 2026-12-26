//! The SQLite database in the data folder: history with a full-text index, and the
//! vocabulary shelves.
//!
//! Removal is real: `secure_delete` zeroes freed content, a removal merges the
//! full-text index so no segment keeps the old tokens, and a `TRUNCATE` checkpoint
//! empties the write-ahead log, so a deleted transcript is gone from the file bytes.
use rusqlite::{
    functions::FunctionFlags, params, params_from_iter, types::Value, Connection, ErrorCode,
    OptionalExtension, Row, Transaction,
};
use std::{fs, path::Path, time::Duration};

use crate::{HistoryEntry, HistoryPage, Shelf, StoreError, Vocabulary};

pub(crate) const DB_FILE: &str = "delulu.db";

/// Bumped with every schema change; each step from the previous version is applied
/// in one transaction.
const SCHEMA_VERSION: i64 = 1;

const SCHEMA_V1: &str = r#"
CREATE TABLE history (
    seq INTEGER PRIMARY KEY,
    id TEXT NOT NULL UNIQUE,
    created_at INTEGER NOT NULL,
    text TEXT NOT NULL,
    raw TEXT,
    language TEXT NOT NULL,
    model TEXT NOT NULL,
    topic TEXT,
    audio_ms INTEGER NOT NULL,
    stt_ms INTEGER NOT NULL,
    total_ms INTEGER NOT NULL,
    cleanup_ms INTEGER
);
CREATE INDEX history_by_time ON history (created_at, seq);

-- Trigrams match any part of a word, like the substring search before it, which
-- matters for Dutch compounds; case and diacritics are ignored.
CREATE VIRTUAL TABLE history_fts USING fts5 (
    text,
    content = 'history',
    content_rowid = 'seq',
    tokenize = 'trigram remove_diacritics 1'
);
CREATE TRIGGER history_fts_insert AFTER INSERT ON history BEGIN
    INSERT INTO history_fts (rowid, text) VALUES (new.seq, new.text);
END;
CREATE TRIGGER history_fts_delete AFTER DELETE ON history BEGIN
    INSERT INTO history_fts (history_fts, rowid, text) VALUES ('delete', old.seq, old.text);
END;
CREATE TRIGGER history_fts_update AFTER UPDATE OF text ON history BEGIN
    INSERT INTO history_fts (history_fts, rowid, text) VALUES ('delete', old.seq, old.text);
    INSERT INTO history_fts (rowid, text) VALUES (new.seq, new.text);
END;

CREATE TABLE shelf (
    id TEXT PRIMARY KEY,
    position INTEGER NOT NULL,
    name TEXT NOT NULL,
    enabled INTEGER NOT NULL
);
CREATE TABLE shelf_term (
    shelf_id TEXT NOT NULL REFERENCES shelf (id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    term TEXT NOT NULL,
    PRIMARY KEY (shelf_id, position)
) WITHOUT ROWID;
"#;

const ENTRY_COLUMNS: &str = "id, created_at, text, raw, language, model, topic, \
     audio_ms, stt_ms, total_ms, cleanup_ms";

pub(crate) fn sql_error(e: rusqlite::Error) -> StoreError {
    StoreError::Io(format!("database: {e}"))
}

/// Why the database could not be opened.
#[derive(Debug)]
pub(crate) enum OpenError {
    /// The file is there but is not a usable database: it can only be moved aside.
    Damaged(String),
    /// Anything else, such as no space, no permission or a schema from a newer
    /// version: the file is left alone.
    Unavailable(String),
}

fn open_error(e: rusqlite::Error) -> OpenError {
    let message = format!("database: {e}");
    match e.sqlite_error_code() {
        Some(ErrorCode::NotADatabase | ErrorCode::DatabaseCorrupt) => OpenError::Damaged(message),
        _ => OpenError::Unavailable(message),
    }
}

/// Opens (or creates) the database and brings its schema up to date.
pub(crate) fn open(path: &Path) -> Result<Connection, OpenError> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)
            .map_err(|e| OpenError::Unavailable(format!("{}: {e}", dir.display())))?;
    }
    let mut conn = Connection::open(path).map_err(open_error)?;
    conn.busy_timeout(Duration::from_secs(5))
        .map_err(open_error)?;
    let mode: String = conn
        .query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))
        .map_err(open_error)?;
    if !mode.eq_ignore_ascii_case("wal") {
        log::warn!("database: journal mode is {mode}, not WAL");
    }
    // FULL: a dictation that was reported saved survives a power cut, as the
    // fsynced append to history.jsonl did.
    conn.execute_batch(
        "PRAGMA synchronous = FULL; PRAGMA secure_delete = ON; PRAGMA foreign_keys = ON;",
    )
    .map_err(open_error)?;
    // SQLite's built-in lower() is ASCII-only. Keep the original Unicode
    // substring semantics for words too short for the trigram index.
    conn.create_scalar_function(
        "history_contains",
        2,
        FunctionFlags::SQLITE_UTF8
            | FunctionFlags::SQLITE_DETERMINISTIC
            | FunctionFlags::SQLITE_DIRECTONLY,
        |ctx| {
            let text = ctx.get_raw(0).as_str()?;
            let terms = ctx.get_raw(1).as_str()?;
            // Search terms are already lowercase. An exact ASCII hit survives
            // Unicode lowercasing, even inside otherwise non-ASCII text.
            if terms.is_ascii() && text.contains(terms) {
                return Ok(true);
            }
            let folded = text.to_lowercase();
            Ok(terms.split_whitespace().all(|word| folded.contains(word)))
        },
    )
    .map_err(open_error)?;
    // Reads the schema, so a damaged one shows now rather than at the first save.
    conn.query_row("SELECT count(*) FROM sqlite_master", [], |row| {
        row.get::<_, i64>(0)
    })
    .map_err(open_error)?;
    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(open_error)?;
    if version > SCHEMA_VERSION {
        return Err(OpenError::Unavailable(format!(
            "{} was made by a newer version of Delulu (schema {version})",
            path.display()
        )));
    }
    if version < 1 {
        let tx = conn.transaction().map_err(open_error)?;
        tx.execute_batch(SCHEMA_V1).map_err(open_error)?;
        tx.execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION}"))
            .map_err(open_error)?;
        tx.commit().map_err(open_error)?;
    }
    // Finishes a scrub that an outside reader kept from emptying the log last time.
    checkpoint(&conn).map_err(|e| OpenError::Unavailable(e.to_string()))?;
    Ok(conn)
}

fn to_sql_ms(ms: u64) -> i64 {
    i64::try_from(ms).unwrap_or(i64::MAX)
}

fn entry_from_row(row: &Row<'_>) -> rusqlite::Result<HistoryEntry> {
    let ms = |i: usize| row.get::<_, i64>(i).map(|v| v.max(0) as u64);
    Ok(HistoryEntry {
        id: row.get(0)?,
        created_at: row.get(1)?,
        text: row.get(2)?,
        raw: row.get(3)?,
        language: row.get(4)?,
        model: row.get(5)?,
        topic: row.get(6)?,
        audio_ms: ms(7)?,
        stt_ms: ms(8)?,
        total_ms: ms(9)?,
        cleanup_ms: row.get::<_, Option<i64>>(10)?.map(|v| v.max(0) as u64),
    })
}

/// Inserts `entry` unless its id is already there. Returns whether it was inserted.
pub(crate) fn insert_entry(conn: &Connection, entry: &HistoryEntry) -> Result<bool, StoreError> {
    let changed = conn
        .prepare_cached(&format!(
            "INSERT OR IGNORE INTO history ({ENTRY_COLUMNS}) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)"
        ))
        .and_then(|mut statement| {
            statement.execute(params![
                entry.id,
                entry.created_at,
                entry.text,
                entry.raw,
                entry.language,
                entry.model,
                entry.topic,
                to_sql_ms(entry.audio_ms),
                to_sql_ms(entry.stt_ms),
                to_sql_ms(entry.total_ms),
                entry.cleanup_ms.map(to_sql_ms),
            ])
        })
        .map_err(sql_error)?;
    Ok(changed == 1)
}

pub(crate) fn entry(conn: &Connection, id: &str) -> Result<Option<HistoryEntry>, StoreError> {
    conn.query_row(
        &format!("SELECT {ENTRY_COLUMNS} FROM history WHERE id = ?1"),
        [id],
        entry_from_row,
    )
    .optional()
    .map_err(sql_error)
}

pub(crate) fn set_total_ms(
    conn: &Connection,
    id: &str,
    total_ms: u64,
) -> Result<Option<HistoryEntry>, StoreError> {
    let changed = conn
        .execute(
            "UPDATE history SET total_ms = ?1 WHERE id = ?2",
            params![to_sql_ms(total_ms), id],
        )
        .map_err(sql_error)?;
    if changed == 0 {
        return Ok(None);
    }
    entry(conn, id)
}

/// The words of a search, split into ones the trigram index can match (three or
/// more characters) and shorter ones, which are matched on the candidates.
fn search_words(query: &str) -> (Vec<String>, Vec<String>) {
    query
        .split_whitespace()
        .map(str::to_string)
        .partition(|word| word.chars().count() >= 3)
}

/// An FTS5 query that needs every word somewhere in the text, each as a quoted string
/// so operators and punctuation in what the user typed are taken literally.
fn match_expression(words: &[String]) -> String {
    words
        .iter()
        .map(|word| format!("\"{}\"", word.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(" AND ")
}

/// Newest first. Every word of `query` must occur in the text, anywhere in a word,
/// ignoring case; words of three or more characters also ignore diacritics.
pub(crate) fn search(
    conn: &Connection,
    query: Option<&str>,
    limit: usize,
) -> Result<Vec<HistoryEntry>, StoreError> {
    HistoryQuery::new(query, None).entries(conn, 0, limit)
}

/// Count and entries see the same snapshot. Only the matching page's text and
/// raw transcript leave SQLite, even when a short search requires a scan.
pub(crate) fn history_page(
    conn: &Connection,
    query: Option<&str>,
    since: Option<i64>,
    offset: u32,
    limit: usize,
) -> Result<HistoryPage, StoreError> {
    let query = HistoryQuery::new(query, since);
    if query.indexed && limit > 0 {
        return query.indexed_page(conn, offset, limit);
    }
    let tx = conn.unchecked_transaction().map_err(sql_error)?;
    let total: i64 = tx
        .prepare_cached(&format!(
            "SELECT count(*) FROM {}{}",
            query.source, query.filter
        ))
        .and_then(|mut stmt| stmt.query_row(params_from_iter(&query.args), |row| row.get(0)))
        .map_err(sql_error)?;
    let total = u32::try_from(total).unwrap_or(u32::MAX);
    let entries = if offset >= total || limit == 0 {
        Vec::new()
    } else {
        query.entries(&tx, offset, limit)?
    };
    tx.commit().map_err(sql_error)?;
    Ok(HistoryPage { total, entries })
}

struct HistoryQuery {
    indexed: bool,
    source: &'static str,
    filter: String,
    args: Vec<Value>,
}

const ORDER: &str = "ORDER BY created_at DESC, seq DESC";

impl HistoryQuery {
    fn new(query: Option<&str>, since: Option<i64>) -> Self {
        let (indexed, short) = search_words(query.unwrap_or(""));
        let mut clauses = Vec::new();
        let mut args = Vec::<Value>::new();
        if let Some(start) = since {
            clauses.push("created_at >= ?");
            args.push(start.into());
        }
        let source = if indexed.is_empty() {
            "history"
        } else {
            clauses.push("history_fts MATCH ?");
            args.push(match_expression(&indexed).into());
            "history JOIN history_fts ON history_fts.rowid = history.seq"
        };
        if !short.is_empty() {
            clauses.push("history_contains(history.text, ?)");
            args.push(short.join(" ").to_lowercase().into());
        }
        let filter = if clauses.is_empty() {
            String::new()
        } else {
            format!(" WHERE {}", clauses.join(" AND "))
        };
        Self {
            indexed: !indexed.is_empty(),
            source,
            filter,
            args,
        }
    }

    fn bounds(&mut self, offset: u32, limit: usize) {
        self.args
            .push(i64::try_from(limit).unwrap_or(i64::MAX).into());
        self.args.push(offset.into());
    }

    fn entries(
        mut self,
        conn: &Connection,
        offset: u32,
        limit: usize,
    ) -> Result<Vec<HistoryEntry>, StoreError> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        self.bounds(offset, limit);
        let filter = self.filter;
        let source = self.source;
        let sql = if self.indexed {
            format!(
                "SELECT {ENTRY_COLUMNS} FROM history WHERE seq IN \
                 (SELECT seq FROM {source}{filter} {ORDER} LIMIT ? OFFSET ?) {ORDER}"
            )
        } else {
            format!("SELECT {ENTRY_COLUMNS} FROM history{filter} {ORDER} LIMIT ? OFFSET ?")
        };
        let mut statement = conn.prepare_cached(&sql).map_err(sql_error)?;
        let rows = statement
            .query_map(params_from_iter(&self.args), entry_from_row)
            .map_err(sql_error)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(sql_error)
    }

    fn indexed_page(
        mut self,
        conn: &Connection,
        offset: u32,
        limit: usize,
    ) -> Result<HistoryPage, StoreError> {
        self.bounds(offset, limit);
        let filter = self.filter;
        let source = self.source;
        // A trigram query must visit every hit to order it by dictation time.
        // Share that work with the count, carrying only keys through the sort.
        // The left join supplies a total even for a page beyond the last hit.
        let sql = format!(
            "WITH hits AS MATERIALIZED (SELECT seq, created_at FROM {source}{filter}) \
             SELECT {ENTRY_COLUMNS}, totals.n FROM (SELECT count(*) AS n FROM hits) totals \
             LEFT JOIN history ON seq IN (SELECT seq FROM hits {ORDER} LIMIT ? OFFSET ?) {ORDER}"
        );
        let mut stmt = conn.prepare_cached(&sql).map_err(sql_error)?;
        let mut rows = stmt
            .query(params_from_iter(&self.args))
            .map_err(sql_error)?;
        let mut page = HistoryPage::default();
        while let Some(row) = rows.next().map_err(sql_error)? {
            if page.entries.is_empty() {
                let total: i64 = row.get("n").map_err(sql_error)?;
                page.total = u32::try_from(total).unwrap_or(u32::MAX);
            }
            if row.get_ref(0).map_err(sql_error)? != rusqlite::types::ValueRef::Null {
                page.entries.push(entry_from_row(row).map_err(sql_error)?);
            }
        }
        Ok(page)
    }
}

/// Merges the full-text index so no old segment still holds the removed tokens,
/// then empties the write-ahead log, which can hold earlier copies of the pages.
fn scrub(conn: &Connection) -> Result<(), StoreError> {
    conn.execute(
        "INSERT INTO history_fts (history_fts) VALUES ('optimize')",
        [],
    )
    .map_err(sql_error)?;
    checkpoint(conn)
}

fn checkpoint(conn: &Connection) -> Result<(), StoreError> {
    let busy: i64 = conn
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row.get(0))
        .map_err(sql_error)?;
    if busy != 0 {
        log::warn!("database: the write-ahead log could not be emptied yet");
    }
    Ok(())
}

pub(crate) fn delete_entry(conn: &Connection, id: &str) -> Result<(), StoreError> {
    let removed = conn
        .execute("DELETE FROM history WHERE id = ?1", [id])
        .map_err(sql_error)?;
    if removed > 0 {
        scrub(conn)?;
    }
    Ok(())
}

/// Removes every entry, rebuilds the file without the freed pages and empties the log.
pub(crate) fn clear(conn: &Connection) -> Result<(), StoreError> {
    conn.execute_batch(
        "DELETE FROM history; INSERT INTO history_fts (history_fts) VALUES ('delete-all'); VACUUM;",
    )
    .map_err(sql_error)?;
    checkpoint(conn)
}

/// Removes entries created before `before_ms`. Returns how many.
pub(crate) fn prune(conn: &Connection, before_ms: i64) -> Result<usize, StoreError> {
    let removed = conn
        .execute("DELETE FROM history WHERE created_at < ?1", [before_ms])
        .map_err(sql_error)?;
    if removed > 0 {
        scrub(conn)?;
    }
    Ok(removed)
}

pub(crate) fn load_vocabulary(conn: &Connection) -> Result<Vocabulary, StoreError> {
    let load = || -> rusqlite::Result<Vocabulary> {
        let mut shelves: Vec<Shelf> = conn
            .prepare("SELECT id, name, enabled FROM shelf ORDER BY position")?
            .query_map([], |row| {
                Ok(Shelf {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    enabled: row.get(2)?,
                    terms: Vec::new(),
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        let mut statement =
            conn.prepare("SELECT term FROM shelf_term WHERE shelf_id = ?1 ORDER BY position")?;
        for shelf in &mut shelves {
            shelf.terms = statement
                .query_map([&shelf.id], |row| row.get(0))?
                .collect::<rusqlite::Result<_>>()?;
        }
        Ok(Vocabulary {
            shelves,
            ..Vocabulary::default()
        })
    };
    load().map_err(sql_error)
}

/// Replaces every shelf and term with `vocabulary`, inside the caller's transaction.
pub(crate) fn save_vocabulary(
    tx: &Transaction<'_>,
    vocabulary: &Vocabulary,
) -> Result<(), StoreError> {
    let save = || -> rusqlite::Result<()> {
        tx.execute_batch("DELETE FROM shelf_term; DELETE FROM shelf;")?;
        let mut add_shelf =
            tx.prepare("INSERT INTO shelf (id, position, name, enabled) VALUES (?1, ?2, ?3, ?4)")?;
        let mut add_term =
            tx.prepare("INSERT INTO shelf_term (shelf_id, position, term) VALUES (?1, ?2, ?3)")?;
        for (position, shelf) in vocabulary.shelves.iter().enumerate() {
            add_shelf.execute(params![
                shelf.id,
                position as i64,
                shelf.name,
                shelf.enabled
            ])?;
            for (at, term) in shelf.terms.iter().enumerate() {
                add_term.execute(params![shelf.id, at as i64, term])?;
            }
        }
        Ok(())
    };
    save().map_err(sql_error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{hint::black_box, time::Instant};

    #[test]
    fn short_search_preserves_unicode_case_and_literal_punctuation() {
        let temp = crate::test_support::TempDir::new();
        let conn = open(&temp.data().join(DB_FILE)).unwrap();
        for text in ["Kelvin É", "abc", "A+b!", "İstanbul", "é", "ÖÖ", "zz a b"] {
            for query in ["k", "É", "a", "+b", "b!", "i", "ÖÖ", "zz a", "b a"] {
                let terms = query.to_lowercase();
                let actual: bool = conn
                    .query_row("SELECT history_contains(?1, ?2)", [text, &terms], |r| {
                        r.get(0)
                    })
                    .unwrap();
                let expected = terms
                    .split_whitespace()
                    .all(|word| text.to_lowercase().contains(word));
                assert_eq!(actual, expected, "{text} with {query}");
            }
        }
    }

    #[test]
    fn limited_lists_stop_early_and_paged_fts_checks_each_candidate_once() {
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        };
        let temp = crate::test_support::TempDir::new();
        let conn = open(&temp.data().join(DB_FILE)).unwrap();
        conn.execute_batch(
            "INSERT INTO history (id, created_at, text, language, model, audio_ms, stt_ms, total_ms)
             VALUES ('first', 10, 'team', 'en', 'fixture', 1, 1, 1),
                    ('newest', 20, 'team', 'en', 'fixture', 1, 1, 1),
                    ('import', 10, 'team', 'en', 'fixture', 1, 1, 1);"
        ).unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = calls.clone();
        conn.create_scalar_function(
            "history_contains",
            2,
            FunctionFlags::SQLITE_UTF8,
            move |_| {
                counter.fetch_add(1, Ordering::Relaxed);
                Ok(true)
            },
        )
        .unwrap();
        let recent = search(&conn, Some("te"), 1).unwrap();
        assert_eq!(recent[0].id, "newest");
        assert_eq!(calls.swap(0, Ordering::Relaxed), 1);
        let page = history_page(&conn, Some("team te"), None, 1, 1).unwrap();
        assert_eq!(page.total, 3);
        assert_eq!(page.entries[0].id, "import");
        assert_eq!(calls.load(Ordering::Relaxed), 3);
        let empty = history_page(&conn, Some("absent"), None, 0, 1).unwrap();
        assert_eq!(empty.total, 0);
        assert!(empty.entries.is_empty());
    }

    // Keep timings out of pass/fail criteria. Run with an optimized build,
    // a private database and the same fixture before and after each change.
    #[test]
    #[ignore = "manual history performance check"]
    fn history_timings() {
        let temp = crate::test_support::TempDir::new();
        let mut conn = open(&temp.data().join(DB_FILE)).unwrap();
        let tx = conn.transaction().unwrap();
        let body = "Prepare the deployment notes for the team. Review the meeting agenda and check each requested change before sending the summary. ".repeat(3);
        for i in 0..12_000 {
            let topic = if i % 23 == 0 { "Rust café" } else { "Project" };
            let entry = HistoryEntry {
                id: i.to_string(),
                created_at: i / 2,
                text: format!("{topic} {body}"),
                raw: Some(body.clone()),
                language: "en".into(),
                model: "fixture".into(),
                topic: None,
                audio_ms: 100,
                stt_ms: 20,
                total_ms: 40,
                cleanup_ms: None,
            };
            insert_entry(&tx, &entry).unwrap();
        }
        tx.commit().unwrap();
        let measure = |label: &str, run: &dyn Fn()| {
            run();
            let mut timings = [Duration::ZERO; 15];
            for time in &mut timings {
                let start = Instant::now();
                run();
                *time = start.elapsed();
            }
            timings.sort_unstable();
            eprintln!("{label} median {:?}", timings[timings.len() / 2]);
        };
        for (query, expected) in [
            (None, 12_000),
            (Some("te"), 12_000),
            (Some("xy"), 0),
            (Some("team"), 12_000),
            (Some("cafe"), 522),
            (Some("team te"), 12_000),
        ] {
            let page = history_page(&conn, query, None, 0, 50).unwrap();
            assert_eq!(page.total, expected);
            assert_eq!(page.entries.len(), expected.min(50) as usize);
            measure(&format!("page {query:?}"), &|| {
                black_box(history_page(&conn, query, None, 0, 50).unwrap());
            });
        }
        measure("recent te", &|| {
            black_box(search(&conn, Some("te"), 50).unwrap());
        });
    }
}
