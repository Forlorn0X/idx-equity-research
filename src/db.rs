use crate::models::{FinancialStatement, Market, NewsItem};
use anyhow::Result;
use rusqlite::{params, Connection};
use std::path::PathBuf;

#[derive(Clone)]
pub struct Db {
    pub path: PathBuf,
}

impl Db {
    pub fn open() -> Result<Self> {
        let dir = PathBuf::from("data");
        std::fs::create_dir_all(&dir)?;
        let path = dir.join("idxresearch.db");
        let db = Db { path: path.clone() };
        db.init()?;
        Ok(db)
    }

    fn conn(&self) -> Result<Connection> {
        Ok(Connection::open(&self.path)?)
    }

    fn init(&self) -> Result<()> {
        let c = self.conn()?;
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
                PRIMARY KEY (ticker, market));",
        )?;
        Ok(())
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

    pub fn get_statements(&self, ticker: &str, market: Market) -> Result<Vec<FinancialStatement>> {
        let c = self.conn()?;
        let mut stmt = c.prepare(
            "SELECT payload FROM statements WHERE ticker=?1 AND market=?2 ORDER BY period_end ASC",
        )?;
        let rows = stmt.query_map(params![ticker, market.as_str()], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for payload in rows.flatten() {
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
        for row in rows.flatten() {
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
        for row in rows.flatten() {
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

    pub fn watchlist(&self) -> Result<Vec<(String, Market)>> {
        let c = self.conn()?;
        let mut stmt = c.prepare("SELECT ticker,market FROM watchlist ORDER BY ticker")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        let mut out = Vec::new();
        for row in rows.flatten() {
            out.push((
                row.0,
                if row.1 == "US" {
                    Market::Us
                } else {
                    Market::Idx
                },
            ));
        }
        if out.is_empty() {
            for t in ["BBCA", "ICBP"] {
                out.push((t.to_string(), Market::Idx));
            }
            out.push(("AAPL".to_string(), Market::Us));
        }
        Ok(out)
    }

    pub fn add_watch(&self, ticker: &str, market: Market) -> Result<()> {
        let c = self.conn()?;
        c.execute(
            "INSERT OR IGNORE INTO watchlist(ticker,market,created_at) VALUES(?1,?2,datetime('now'))",
            params![ticker, market.as_str()],
        )?;
        Ok(())
    }
}
