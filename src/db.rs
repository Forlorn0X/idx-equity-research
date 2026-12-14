use crate::models::{FinancialStatement, Market, NewsItem};
use anyhow::Result;
use rusqlite::{params, Connection};
use std::path::PathBuf;

#[derive(Debug, Clone, Default)]
#[allow(dead_code)]
pub struct FilingBrief {
    pub ticker: String,
    pub market: String,
    pub source_hash: String,
    pub local_brief: String,
    pub ai_brief: String,
    pub ai_model: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Default)]
pub struct DocChunk {
    pub doc_kind: String,
    pub page: i64,
    pub section: String,
    pub text: String,
}

const SCHEMA_VERSION: i64 = 1;

/// Ordered schema migrations, each applied in its own transaction with
/// `PRAGMA user_version` set inside it. v1 is a baseline marker only: the
/// current schema is created by `ensure_schema` (idempotent CREATE IF NOT EXISTS).
/// Additive only (`ADD COLUMN` with a default), never DROP/RENAME, so an older
/// binary can still open a restored backup.
const MIGRATIONS: &[(i64, &str)] = &[(1, "")];

fn has_user_tables(c: &Connection) -> Result<bool> {
    let n: i64 = c.query_row(
        "SELECT count(*) FROM sqlite_master WHERE type IN ('table','view') AND name NOT LIKE 'sqlite_%'",
        [],
        |r| r.get(0),
    )?;
    Ok(n > 0)
}

fn apply_migrations(c: &mut Connection, from: i64) -> Result<()> {
    for (ver, sql) in MIGRATIONS.iter().filter(|(v, _)| *v > from) {
        let tx = c.transaction()?;
        if !sql.is_empty() {
            tx.execute_batch(sql)?;
        }
        tx.pragma_update(None, "user_version", *ver)?;
        tx.commit()?;
    }
    Ok(())
}

fn ensure_schema(c: &Connection) -> Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS statements (
                ticker TEXT NOT NULL, market TEXT NOT NULL, period_end TEXT NOT NULL,
                payload TEXT NOT NULL, updated_at TEXT NOT NULL,
                PRIMARY KEY (ticker, market, period_end));
             CREATE TABLE IF NOT EXISTS news (
                id TEXT PRIMARY KEY, ticker TEXT NOT NULL, title TEXT NOT NULL,
                link TEXT NOT NULL, source TEXT, published TEXT, summary TEXT,
                tags TEXT, official INTEGER DEFAULT 0, fetched_at TEXT);
             CREATE TABLE IF NOT EXISTS doc_sections (
                ticker TEXT NOT NULL, market TEXT NOT NULL, section TEXT NOT NULL,
                payload TEXT NOT NULL, updated_at TEXT NOT NULL,
                PRIMARY KEY (ticker, market, section));
             CREATE TABLE IF NOT EXISTS watchlist (
                ticker TEXT NOT NULL, market TEXT NOT NULL,
                created_at TEXT NOT NULL,
                PRIMARY KEY (ticker, market));
             CREATE TABLE IF NOT EXISTS app_prefs (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL,
                updated_at TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS filing_briefs (
                ticker TEXT NOT NULL,
                market TEXT NOT NULL,
                source_hash TEXT NOT NULL,
                local_brief TEXT NOT NULL,
                ai_brief TEXT NOT NULL DEFAULT '',
                ai_model TEXT NOT NULL DEFAULT '',
                updated_at TEXT NOT NULL,
                PRIMARY KEY (ticker, market));
             CREATE TABLE IF NOT EXISTS doc_chunks (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                ticker TEXT NOT NULL,
                market TEXT NOT NULL,
                doc_kind TEXT NOT NULL,
                page INTEGER NOT NULL,
                section TEXT NOT NULL,
                text TEXT NOT NULL);
             CREATE INDEX IF NOT EXISTS idx_doc_chunks_tm ON doc_chunks(ticker, market, doc_kind);
             CREATE VIRTUAL TABLE IF NOT EXISTS doc_chunks_fts USING fts5(
                ticker UNINDEXED,
                market UNINDEXED,
                doc_kind UNINDEXED,
                page UNINDEXED,
                section UNINDEXED,
                text,
                tokenize='porter unicode61');",
    )?;
    Ok(())
}

#[derive(Clone, Debug)]
pub struct Db {
    pub path: PathBuf,
}

impl Db {
    pub fn open() -> Result<Self> {
        let dir = PathBuf::from("data");
        std::fs::create_dir_all(&dir)?;
        let path = dir.join("idxresearch.db");
        Self::open_at(path)
    }

    pub fn open_at(path: PathBuf) -> Result<Self> {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let db = Db { path };
        db.init()?;
        Ok(db)
    }

    fn conn(&self) -> Result<Connection> {
        let c = Connection::open(&self.path)?;
        let _ = c.busy_timeout(std::time::Duration::from_secs(5));
        Ok(c)
    }

    fn init(&self) -> Result<()> {
        let mut c = self.conn()?;
        c.execute_batch("PRAGMA journal_mode=WAL;")?;
        let version: i64 = c.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version > SCHEMA_VERSION {
            anyhow::bail!(
                "database '{}' uses schema v{version} from a newer version of the app (this build supports up to v{SCHEMA_VERSION}); update the app or restore a backup",
                self.path.display()
            );
        }
        let existing = has_user_tables(&c)?;
        if existing && version < SCHEMA_VERSION {
            let backup = self.backup_before_migration(&c, version)?;
            eprintln!(
                "db: backed up {} to {} before migrating v{version} -> v{SCHEMA_VERSION}",
                self.path.display(),
                backup.display()
            );
            apply_migrations(&mut c, version)?;
        }
        ensure_schema(&c)?;
        if !existing {
            c.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        }
        Ok(())
    }

    /// Snapshot the DB with `VACUUM INTO` before the first migration, verify the
    /// copy, and keep only the 3 newest backups next to the database file.
    fn backup_before_migration(&self, c: &Connection, from: i64) -> Result<PathBuf> {
        let dir = self
            .path
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| PathBuf::from("."));
        let file = self
            .path
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "idxresearch.db".to_string());
        let ts = chrono::Utc::now().format("%Y%m%dT%H%M%SZ");
        let bak = dir.join(format!("{file}.bak-v{from}-{ts}"));
        let lit = bak.to_string_lossy().replace('\'', "''");
        c.execute_batch(&format!("VACUUM INTO '{lit}'"))?;
        {
            let bc = Connection::open(&bak)?;
            let ok: String = bc.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
            anyhow::ensure!(ok == "ok", "backup integrity check failed: {ok}");
            let bv: i64 = bc.query_row("PRAGMA user_version", [], |r| r.get(0))?;
            anyhow::ensure!(bv == from, "backup has schema v{bv}, expected v{from}");
        }
        // Keep only the 3 newest backups.
        let prefix = format!("{file}.bak-v");
        if let Ok(rd) = std::fs::read_dir(&dir) {
            let mut baks: Vec<PathBuf> = rd
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name()
                        .map(|n| n.to_string_lossy().starts_with(&prefix))
                        .unwrap_or(false)
                })
                .collect();
            baks.sort();
            while baks.len() > 3 {
                let old = baks.remove(0);
                let _ = std::fs::remove_file(old);
            }
        }
        Ok(bak)
    }

    pub fn upsert_statement(&self, s: &FinancialStatement) -> Result<()> {
        let c = self.conn()?;
        // Merge-fill: never overwrite a known field with null. Yahoo's IDX
        // statements carry income only; an uploaded PDF may have supplied
        // balance-sheet fields for the same period (and vice versa).
        let payload = {
            let new_val = serde_json::to_value(s)?;
            let existing: Option<String> = c
                .query_row(
                    "SELECT payload FROM statements WHERE ticker=?1 AND market=?2 AND period_end=?3",
                    params![s.ticker, s.market.as_str(), s.period_end],
                    |r| r.get(0),
                )
                .ok();
            let merged = match existing {
                Some(old_str) => {
                    let mut merged = new_val.clone();
                    if let (Some(m), Some(old)) = (
                        merged.as_object_mut(),
                        serde_json::from_str::<serde_json::Value>(&old_str).ok(),
                    ) {
                        if let Some(old_obj) = old.as_object() {
                            for (k, v) in old_obj {
                                let cur = m.get(k);
                                // Treat null AND numeric 0.0 as missing: a 0
                                // revenue/asset value from a mis-parsed cover
                                // table must not overwrite a real figure.
                                let cur_missing = match cur {
                                    None | Some(serde_json::Value::Null) => true,
                                    Some(serde_json::Value::Number(n)) => {
                                        n.as_f64() == Some(0.0)
                                            && matches!(v, serde_json::Value::Number(on) if on.as_f64() != Some(0.0))
                                    }
                                    _ => false,
                                };
                                if cur_missing && !v.is_null() {
                                    m.insert(k.clone(), v.clone());
                                }
                            }
                        }
                    }
                    serde_json::to_string(&merged)?
                }
                None => serde_json::to_string(&new_val)?,
            };
            merged
        };
        c.execute(
            "INSERT INTO statements(ticker,market,period_end,payload,updated_at)
             VALUES(?1,?2,?3,?4,datetime('now'))
             ON CONFLICT(ticker,market,period_end) DO UPDATE SET payload=excluded.payload, updated_at=excluded.updated_at",
            params![s.ticker, s.market.as_str(), s.period_end, payload],
        )?;
        Ok(())
    }

    pub fn clear_statements(&self, ticker: &str, market: Market) -> Result<()> {
        let c = self.conn()?;
        c.execute(
            "DELETE FROM statements WHERE ticker=?1 AND market=?2",
            params![ticker, market.as_str()],
        )?;
        Ok(())
    }

    pub fn get_statements(&self, ticker: &str, market: Market) -> Result<Vec<FinancialStatement>> {
        let c = self.conn()?;
        let mut stmt = c.prepare(
            "SELECT payload FROM statements WHERE ticker=?1 AND market=?2 ORDER BY period_end ASC",
        )?;
        let rows = stmt.query_map(params![ticker, market.as_str()], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for payload in rows {
            let payload = payload?;
            if let Ok(s) = serde_json::from_str::<FinancialStatement>(&payload) {
                out.push(s);
            }
        }
        Ok(out)
    }

    pub fn upsert_news(&self, ticker: &str, items: &[NewsItem]) -> Result<()> {
        let c = self.conn()?;
        for n in items {
            let id_src = if !n.link.is_empty() {
                n.link.clone()
            } else {
                n.title.clone()
            };
            let id = {
                use sha2::Digest;
                let h = sha2::Sha256::digest(id_src.as_bytes());
                hex::encode(&h[..8])
            };
            let _ = c.execute(
                "INSERT OR REPLACE INTO news(id,ticker,title,link,source,published,summary,tags,official,fetched_at)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,datetime('now'))",
                params![
                    id,
                    ticker,
                    n.title,
                    n.link,
                    n.source,
                    n.published,
                    n.summary,
                    n.tags.join(","),
                    if n.official { 1 } else { 0 }
                ],
            );
        }
        Ok(())
    }

    pub fn get_news(&self, ticker: &str, limit: usize) -> Result<Vec<NewsItem>> {
        let c = self.conn()?;
        let mut stmt = c.prepare(
            "SELECT title,link,source,published,summary,tags,official FROM news
             WHERE ticker=?1 ORDER BY published DESC, fetched_at DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![ticker, limit as i64], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, i64>(6)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let row = row?;
            out.push(NewsItem {
                title: row.0,
                link: row.1,
                source: row.2,
                published: row.3,
                summary: row.4,
                tags: row
                    .5
                    .split(',')
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string())
                    .collect(),
                official: row.6 != 0,
            });
        }
        Ok(out)
    }

    pub fn upsert_section(
        &self,
        ticker: &str,
        market: Market,
        section: &str,
        payload: &str,
    ) -> Result<()> {
        if payload.trim().is_empty() {
            return Ok(());
        }
        let c = self.conn()?;
        c.execute(
            "INSERT INTO doc_sections(ticker,market,section,payload,updated_at)
             VALUES(?1,?2,?3,?4,datetime('now'))
             ON CONFLICT(ticker,market,section) DO UPDATE SET payload=excluded.payload, updated_at=excluded.updated_at",
            params![ticker, market.as_str(), section, payload],
        )?;
        Ok(())
    }

    pub fn get_sections(
        &self,
        ticker: &str,
        market: Market,
    ) -> Result<std::collections::HashMap<String, String>> {
        let c = self.conn()?;
        let mut stmt =
            c.prepare("SELECT section,payload FROM doc_sections WHERE ticker=?1 AND market=?2")?;
        let rows = stmt.query_map(params![ticker, market.as_str()], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        let mut out = std::collections::HashMap::new();
        for row in rows {
            let row = row?;
            out.insert(row.0, row.1);
        }
        Ok(out)
    }

    pub fn filing_ticker_count(&self) -> Result<i64> {
        let c = self.conn()?;
        let n: i64 = c.query_row("SELECT COUNT(DISTINCT ticker) FROM statements", [], |r| {
            r.get(0)
        })?;
        Ok(n)
    }

    pub fn get_pref(&self, key: &str) -> Option<String> {
        let c = self.conn().ok()?;
        c.query_row(
            "SELECT value FROM app_prefs WHERE key=?1",
            params![key],
            |r| r.get::<_, String>(0),
        )
        .ok()
    }

    pub fn set_pref(&self, key: &str, value: &str) -> Result<()> {
        let c = self.conn()?;
        c.execute(
            "INSERT INTO app_prefs(key,value,updated_at) VALUES(?1,?2,datetime('now'))
             ON CONFLICT(key) DO UPDATE SET value=excluded.value, updated_at=excluded.updated_at",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn watchlist(&self) -> Result<Vec<(String, Market)>> {
        let c = self.conn()?;
        let seeded: Option<String> = c
            .query_row(
                "SELECT value FROM app_prefs WHERE key='watchlist_seeded'",
                [],
                |r| r.get(0),
            )
            .ok();
        if seeded.is_none() {
            let defaults: [(&str, &str); 10] = [
                ("BBCA", "IDX"),
                ("ICBP", "IDX"),
                ("AAPL", "US"),
                ("BBRI", "IDX"),
                ("BMRI", "IDX"),
                ("BBNI", "IDX"),
                ("TLKM", "IDX"),
                ("NVDA", "US"),
                ("MSFT", "US"),
                ("JPM", "US"),
            ];
            for (t, m) in defaults {
                let _ = c.execute(
                    "INSERT OR IGNORE INTO watchlist(ticker,market,created_at) VALUES(?1,?2,datetime('now'))",
                    params![t, m],
                );
            }
            let _ = c.execute(
                "INSERT INTO app_prefs(key,value,updated_at) VALUES('watchlist_seeded','1',datetime('now'))
                 ON CONFLICT(key) DO UPDATE SET value='1', updated_at=excluded.updated_at",
                [],
            );
        }
        let mut stmt = c.prepare("SELECT ticker,market FROM watchlist ORDER BY rowid ASC")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        let mut out = Vec::new();
        for row in rows {
            let row = row?;
            out.push((
                row.0,
                if row.1 == "US" {
                    Market::Us
                } else {
                    Market::Idx
                },
            ));
        }
        Ok(out)
    }

    pub fn add_watch(&self, ticker: &str, market: Market) -> Result<()> {
        let c = self.conn()?;
        let t = ticker.trim().to_uppercase();
        if t.is_empty() {
            return Ok(());
        }
        let _ = c.execute(
            "INSERT INTO app_prefs(key,value,updated_at) VALUES('watchlist_seeded','1',datetime('now'))
             ON CONFLICT(key) DO UPDATE SET value='1', updated_at=excluded.updated_at",
            [],
        );
        // Remove any duplicate under opposite market so one ticker appears once
        let _ = c.execute(
            "DELETE FROM watchlist WHERE UPPER(ticker)=UPPER(?1)",
            params![&t],
        );
        c.execute(
            "INSERT OR IGNORE INTO watchlist(ticker,market,created_at) VALUES(?1,?2,datetime('now'))",
            params![&t, market.as_str()],
        )?;
        Ok(())
    }

    pub fn remove_watch(&self, ticker: &str) -> Result<()> {
        let c = self.conn()?;
        let t = ticker.trim().to_uppercase();
        if t.is_empty() {
            return Ok(());
        }
        let _ = c.execute(
            "INSERT INTO app_prefs(key,value,updated_at) VALUES('watchlist_seeded','1',datetime('now'))
             ON CONFLICT(key) DO UPDATE SET value='1', updated_at=excluded.updated_at",
            [],
        );
        c.execute(
            "DELETE FROM watchlist WHERE UPPER(ticker)=UPPER(?1)",
            params![&t],
        )?;
        Ok(())
    }

    /// Save or refresh the local structured Filing Intelligence Brief.
    /// If `source_hash` changed (new PDFs downloaded/uploaded), clears stale `ai_brief`
    /// so the hybrid background distiller regenerates it cleanly.
    pub fn upsert_local_brief(
        &self,
        ticker: &str,
        market: Market,
        source_hash: &str,
        local_brief: &str,
    ) -> Result<()> {
        let c = self.conn()?;
        let t = ticker.trim().to_uppercase();
        let m = market.as_str();
        let existing_hash: Option<String> = c
            .query_row(
                "SELECT source_hash FROM filing_briefs WHERE ticker=?1 AND market=?2",
                params![&t, m],
                |r| r.get(0),
            )
            .ok();
        if existing_hash.as_deref() == Some(source_hash) {
            c.execute(
                "UPDATE filing_briefs SET local_brief=?3, updated_at=datetime('now')
                 WHERE ticker=?1 AND market=?2",
                params![&t, m, local_brief],
            )?;
        } else {
            c.execute(
                "INSERT INTO filing_briefs(ticker,market,source_hash,local_brief,ai_brief,ai_model,updated_at)
                 VALUES(?1,?2,?3,?4,'','',datetime('now'))
                 ON CONFLICT(ticker,market) DO UPDATE SET
                    source_hash=excluded.source_hash,
                    local_brief=excluded.local_brief,
                    ai_brief='',
                    ai_model='',
                    updated_at=excluded.updated_at",
                params![&t, m, source_hash, local_brief],
            )?;
        }
        Ok(())
    }

    /// Save the one-time LLM-distilled institutional brief for a matching `source_hash`.
    pub fn upsert_ai_brief(
        &self,
        ticker: &str,
        market: Market,
        source_hash: &str,
        ai_brief: &str,
        ai_model: &str,
    ) -> Result<()> {
        let c = self.conn()?;
        let t = ticker.trim().to_uppercase();
        let m = market.as_str();
        c.execute(
            "INSERT INTO filing_briefs(ticker,market,source_hash,local_brief,ai_brief,ai_model,updated_at)
             VALUES(?1,?2,?3,'',?4,?5,datetime('now'))
             ON CONFLICT(ticker,market) DO UPDATE SET
                source_hash=excluded.source_hash,
                ai_brief=excluded.ai_brief,
                ai_model=excluded.ai_model,
                updated_at=excluded.updated_at",
            params![&t, m, source_hash, ai_brief, ai_model],
        )?;
        Ok(())
    }

    pub fn get_filing_brief(&self, ticker: &str, market: Market) -> Result<Option<FilingBrief>> {
        let c = self.conn()?;
        let t = ticker.trim().to_uppercase();
        let m = market.as_str();
        let res = c.query_row(
            "SELECT ticker,market,source_hash,local_brief,ai_brief,ai_model,updated_at
             FROM filing_briefs WHERE ticker=?1 AND market=?2",
            params![&t, m],
            |r| {
                Ok(FilingBrief {
                    ticker: r.get(0)?,
                    market: r.get(1)?,
                    source_hash: r.get(2)?,
                    local_brief: r.get(3)?,
                    ai_brief: r.get(4)?,
                    ai_model: r.get(5)?,
                    updated_at: r.get(6)?,
                })
            },
        );
        match res {
            Ok(b) => Ok(Some(b)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// Replace all indexed FTS5 chunks for one `(ticker, market, doc_kind)` atomically.
    pub fn replace_doc_chunks(
        &self,
        ticker: &str,
        market: Market,
        doc_kind: &str,
        chunks: &[DocChunk],
    ) -> Result<()> {
        let mut c = self.conn()?;
        let t = ticker.trim().to_uppercase();
        let m = market.as_str();
        let tx = c.transaction()?;
        tx.execute(
            "DELETE FROM doc_chunks WHERE ticker=?1 AND market=?2 AND doc_kind=?3",
            params![&t, m, doc_kind],
        )?;
        tx.execute(
            "DELETE FROM doc_chunks_fts WHERE ticker=?1 AND market=?2 AND doc_kind=?3",
            params![&t, m, doc_kind],
        )?;
        {
            let mut ins_tbl = tx.prepare(
                "INSERT INTO doc_chunks(ticker,market,doc_kind,page,section,text)
                 VALUES(?1,?2,?3,?4,?5,?6)",
            )?;
            let mut ins_fts = tx.prepare(
                "INSERT INTO doc_chunks_fts(ticker,market,doc_kind,page,section,text)
                 VALUES(?1,?2,?3,?4,?5,?6)",
            )?;
            for ch in chunks {
                if ch.text.trim().is_empty() {
                    continue;
                }
                ins_tbl.execute(params![&t, m, doc_kind, ch.page, &ch.section, &ch.text])?;
                ins_fts.execute(params![&t, m, doc_kind, ch.page, &ch.section, &ch.text])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn count_doc_chunks(&self, ticker: &str, market: Market) -> Result<usize> {
        let c = self.conn()?;
        let t = ticker.trim().to_uppercase();
        let m = market.as_str();
        let cnt: i64 = c.query_row(
            "SELECT COUNT(*) FROM doc_chunks WHERE ticker=?1 AND market=?2",
            params![&t, m],
            |r| r.get(0),
        )?;
        Ok(cnt.max(0) as usize)
    }

    /// BM25-ranked sub-5ms FTS5 passage retrieval across all indexed PDFs for a ticker.
    pub fn search_doc_chunks(
        &self,
        ticker: &str,
        market: Market,
        query: &str,
        limit: usize,
    ) -> Result<Vec<DocChunk>> {
        let fts_query = build_fts_query(query);
        if fts_query.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let c = self.conn()?;
        let t = ticker.trim().to_uppercase();
        let m = market.as_str();
        let mut stmt = c.prepare(
            "SELECT doc_kind, page, section, text
             FROM doc_chunks_fts
             WHERE doc_chunks_fts MATCH ?1 AND ticker=?2 AND market=?3
             ORDER BY bm25(doc_chunks_fts)
             LIMIT ?4",
        )?;
        let rows = stmt.query_map(params![&fts_query, &t, m, limit as i64], |r| {
            Ok(DocChunk {
                doc_kind: r.get(0)?,
                page: r.get(1)?,
                section: r.get(2)?,
                text: r.get(3)?,
            })
        })?;
        let mut out = Vec::new();
        for ch in rows {
            out.push(ch?);
        }
        Ok(out)
    }
}

fn build_fts_query(raw: &str) -> String {
    const STOP: &[&str] = &[
        "the",
        "and",
        "for",
        "with",
        "from",
        "that",
        "this",
        "what",
        "when",
        "where",
        "which",
        "does",
        "how",
        "are",
        "was",
        "were",
        "has",
        "have",
        "had",
        "can",
        "will",
        "about",
        "into",
        "your",
        "their",
        "company",
        "stock",
        "share",
        "shares",
        "tell",
        "give",
        "show",
        "explain",
        "summarize",
        "summary",
        "loaded",
        "filing",
        "filings",
        "report",
        "reports",
        "apa",
        "yang",
        "dari",
        "untuk",
        "dengan",
        "pada",
        "adalah",
        "tentang",
        "bagaimana",
        "berapa",
    ];
    let mut terms: Vec<String> = Vec::new();
    for tok in raw
        .split(|c: char| !c.is_alphanumeric())
        .map(|s| s.trim().to_lowercase())
    {
        if tok.len() < 2 || STOP.contains(&tok.as_str()) {
            continue;
        }
        if !terms.contains(&tok) {
            terms.push(tok);
        }
        if terms.len() >= 10 {
            break;
        }
    }
    if terms.is_empty() {
        for tok in raw
            .split(|c: char| !c.is_alphanumeric())
            .map(|s| s.trim().to_lowercase())
        {
            if tok.len() >= 2 && !terms.contains(&tok) {
                terms.push(tok);
                if terms.len() >= 5 {
                    break;
                }
            }
        }
    }
    terms
        .into_iter()
        .map(|t| format!("\"{}\"", t))
        .collect::<Vec<_>>()
        .join(" OR ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fts_chunk_search_and_brief_invalidation() {
        let stamp = chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0);
        let p = std::env::temp_dir().join(format!("idx_test_fts_{stamp}.db"));
        let db = Db::open_at(p.clone()).expect("open temp db");

        db.replace_doc_chunks(
            "TSM",
            Market::Us,
            "esg",
            &[
                DocChunk {
                    doc_kind: "esg".into(),
                    page: 18,
                    section: "esg".into(),
                    text: "TSMC committed to net zero emissions across Scope 1 and Scope 2 by 2050 and 100% renewable energy (RE100) by 2040.".into(),
                },
                DocChunk {
                    doc_kind: "esg".into(),
                    page: 74,
                    section: "esg".into(),
                    text: "Water reclamation rate reached 86.7% at Taiwan fabs with reclaimed water plants expanding.".into(),
                },
            ],
        )
        .expect("index chunks");

        assert_eq!(db.count_doc_chunks("TSM", Market::Us).unwrap(), 2);
        let hits = db
            .search_doc_chunks(
                "TSM",
                Market::Us,
                "What's TSMC's water reclamation rate (%)?",
                2,
            )
            .expect("search chunks");
        assert!(!hits.is_empty());
        assert_eq!(hits[0].page, 74);

        // Brief upsert + AI brief + source_hash invalidation
        db.upsert_local_brief("TSM", Market::Us, "hash_v1", "Local brief v1")
            .unwrap();
        db.upsert_ai_brief(
            "TSM",
            Market::Us,
            "hash_v1",
            "AI brief v1",
            "gemini-2.5-flash",
        )
        .unwrap();
        let b1 = db.get_filing_brief("TSM", Market::Us).unwrap().unwrap();
        assert_eq!(b1.ai_brief, "AI brief v1");

        // Same hash keeps ai_brief
        db.upsert_local_brief("TSM", Market::Us, "hash_v1", "Local brief v1 updated")
            .unwrap();
        let b2 = db.get_filing_brief("TSM", Market::Us).unwrap().unwrap();
        assert_eq!(b2.ai_brief, "AI brief v1");

        // New hash invalidates stale ai_brief
        db.upsert_local_brief("TSM", Market::Us, "hash_v2", "Local brief v2")
            .unwrap();
        let b3 = db.get_filing_brief("TSM", Market::Us).unwrap().unwrap();
        assert_eq!(b3.source_hash, "hash_v2");
        assert!(b3.ai_brief.is_empty());

        let _ = std::fs::remove_file(&p);
        let _ = std::fs::remove_file(p.with_extension("db-wal"));
        let _ = std::fs::remove_file(p.with_extension("db-shm"));
    }

    #[test]
    fn legacy_db_migrates_with_backup_and_keeps_data() {
        let stamp = chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("idx_test_migrate_{stamp}"));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let p = dir.join("idxresearch.db");
        {
            let c = Connection::open(&p).expect("legacy db");
            c.execute_batch(
                "CREATE TABLE statements (
                    ticker TEXT NOT NULL, market TEXT NOT NULL, period_end TEXT NOT NULL,
                    payload TEXT NOT NULL, updated_at TEXT NOT NULL,
                    PRIMARY KEY (ticker, market, period_end));
                 INSERT INTO statements VALUES ('AAPL','US','2024-09-28','{}','2024-10-01');",
            )
            .expect("legacy schema");
        }

        let db = Db::open_at(p.clone()).expect("open legacy db");
        drop(db);

        let c = Connection::open(&p).expect("reopen");
        let v: i64 = c
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(v, SCHEMA_VERSION);
        let n: i64 = c
            .query_row("SELECT count(*) FROM statements", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1, "legacy row must survive");
        drop(c);

        let baks = || {
            std::fs::read_dir(&dir)
                .unwrap()
                .flatten()
                .filter(|e| e.file_name().to_string_lossy().contains(".bak-v0-"))
                .count()
        };
        assert_eq!(baks(), 1, "one backup before migration");

        // Re-opening a migrated DB must not migrate or back up again.
        let db = Db::open_at(p.clone()).expect("reopen migrated db");
        drop(db);
        assert_eq!(baks(), 1, "no second backup");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn newer_schema_is_refused() {
        let stamp = chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("idx_test_newer_{stamp}"));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let p = dir.join("idxresearch.db");
        {
            let c = Connection::open(&p).expect("db");
            c.execute_batch("CREATE TABLE statements (id INTEGER); PRAGMA user_version = 99;")
                .expect("newer schema");
        }
        let err = Db::open_at(p).expect_err("must refuse a newer schema");
        assert!(err.to_string().contains("newer"), "unexpected error: {err}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
