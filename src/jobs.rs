//! Persistent background-job store.
//!
//! Jobs used to live only in an in-memory map on `AppState`, so a navigation
//! lost the id and a restart lost the job entirely. They are now rows in the
//! SQLite database: the download/analysis task writes progress through these
//! helpers and any page (or the topbar indicator) can read them back.

use crate::db::Db;
use anyhow::Result;
use rusqlite::params;

/// How long a running job stays visible in the indicator without progress
/// updates before it is treated as abandoned.
const RUNNING_WINDOW: &str = "-10 minutes";
/// How long a finished job stays visible so the indicator can flash its result.
const FINISHED_WINDOW: &str = "-30 seconds";

#[derive(Debug, Clone, Default)]
pub struct Job {
    pub id: String,
    pub kind: String,
    pub ticker: String,
    pub href: String,
    pub stage: String,
    pub pct: u8,
    pub status: String,
    pub error: Option<String>,
    pub note: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl Job {
    pub fn is_running(&self) -> bool {
        self.status == "running"
    }

    pub fn is_finished(&self) -> bool {
        matches!(self.status.as_str(), "done" | "failed" | "interrupted")
    }
}

/// Create a running job row and return its id.
pub fn create(db: &Db, kind: &str, ticker: &str, href: &str) -> String {
    let id = new_id();
    if let Ok(c) = db.conn() {
        let _ = c.execute(
            "INSERT INTO jobs(id,kind,ticker,href,stage,pct,status,created_at,updated_at)
             VALUES(?1,?2,?3,?4,'Starting…',5,'running',datetime('now'),datetime('now'))",
            params![id, kind, ticker, href],
        );
    }
    id
}

/// A timestamp+counter id, unique per process and readable in URLs.
fn new_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{}-{}", chrono::Utc::now().timestamp_millis(), n)
}

pub fn set(db: &Db, id: &str, stage: &str, pct: u8) {
    if let Ok(c) = db.conn() {
        let _ = c.execute(
            "UPDATE jobs SET stage=?2, pct=?3, updated_at=datetime('now') WHERE id=?1",
            params![id, stage, pct.min(100)],
        );
    }
}

pub fn set_note(db: &Db, id: &str, note: &str) {
    if let Ok(c) = db.conn() {
        let _ = c.execute(
            "UPDATE jobs SET note=?2, updated_at=datetime('now') WHERE id=?1",
            params![id, note],
        );
    }
}

pub fn finish(db: &Db, id: &str, error: Option<String>) {
    let (status, stage) = if error.is_some() {
        ("failed", "Failed")
    } else {
        ("done", "Done")
    };
    if let Ok(c) = db.conn() {
        let _ = c.execute(
            "UPDATE jobs SET status=?2, stage=?3, pct=100, error=?4, updated_at=datetime('now')
             WHERE id=?1",
            params![id, status, stage, error],
        );
    }
}

pub fn get(db: &Db, id: &str) -> Option<Job> {
    let c = db.conn().ok()?;
    c.query_row(
        "SELECT id,kind,ticker,href,stage,pct,status,error,note,created_at,updated_at
         FROM jobs WHERE id=?1",
        params![id],
        row_to_job,
    )
    .ok()
}

/// Jobs worth showing in the global indicator: live ones, plus just-finished
/// ones so the topbar can flash success/failure before they disappear.
pub fn active(db: &Db) -> Vec<Job> {
    let Ok(c) = db.conn() else {
        return Vec::new();
    };
    let Ok(mut stmt) = c.prepare(
        "SELECT id,kind,ticker,href,stage,pct,status,error,note,created_at,updated_at
         FROM jobs
         WHERE (status='running' AND updated_at >= datetime('now', ?1))
            OR (status<>'running' AND updated_at >= datetime('now', ?2))
         ORDER BY created_at ASC",
    ) else {
        return Vec::new();
    };
    stmt.query_map(params![RUNNING_WINDOW, FINISHED_WINDOW], row_to_job)
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
}

fn row_to_job(r: &rusqlite::Row<'_>) -> rusqlite::Result<Job> {
    Ok(Job {
        id: r.get(0)?,
        kind: r.get(1)?,
        ticker: r.get(2)?,
        href: r.get(3)?,
        stage: r.get(4)?,
        pct: r.get::<_, i64>(5)?.clamp(0, 100) as u8,
        status: r.get(6)?,
        error: r.get(7)?,
        note: r.get(8)?,
        created_at: r.get(9)?,
        updated_at: r.get(10)?,
    })
}

/// Anything still marked running at startup cannot be: its task died with the
/// previous process. Mark it interrupted so the UI stops showing a live bar.
pub fn mark_interrupted(db: &Db) -> Result<usize> {
    let c = db.conn()?;
    let n = c.execute(
        "UPDATE jobs
         SET status='interrupted', stage='Interrupted',
             error='The app restarted before this job finished.',
             updated_at=datetime('now')
         WHERE status='running'",
        [],
    )?;
    Ok(n)
}

/// Drop old rows so the table does not grow forever.
pub fn prune(db: &Db) {
    if let Ok(c) = db.conn() {
        let _ = c.execute(
            "DELETE FROM jobs WHERE created_at < datetime('now','-7 days')",
            [],
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_db() -> (Db, std::path::PathBuf) {
        let path = std::env::temp_dir().join(format!(
            "idxresearch_jobs_test_{}_{}.sqlite",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        (Db::open_at(path.clone()).unwrap(), path)
    }

    fn cleanup(path: &std::path::Path) {
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
        }
    }

    #[test]
    fn job_lifecycle_persists() {
        let (db, path) = test_db();
        let id = create(&db, "Auto-download", "BBCA", "/stock/BBCA?market=IDX");
        let j = get(&db, &id).expect("job row");
        assert!(j.is_running());
        assert_eq!(j.ticker, "BBCA");

        set(&db, &id, "Downloading statements…", 40);
        assert_eq!(get(&db, &id).unwrap().pct, 40);

        set_note(&db, &id, "annual report missing");
        finish(&db, &id, None);
        let j = get(&db, &id).unwrap();
        assert!(j.is_finished());
        assert_eq!(j.status, "done");
        assert_eq!(j.pct, 100);
        assert_eq!(j.note.as_deref(), Some("annual report missing"));
        cleanup(&path);
    }

    #[test]
    fn restart_marks_running_jobs_interrupted() {
        let (db, path) = test_db();
        let id = create(&db, "Filing analysis", "NVDA", "/stock/NVDA?market=US");
        assert_eq!(mark_interrupted(&db).unwrap(), 1);
        let j = get(&db, &id).unwrap();
        assert_eq!(j.status, "interrupted");
        assert!(j.error.is_some());
        // A second call finds nothing left running.
        assert_eq!(mark_interrupted(&db).unwrap(), 0);
        cleanup(&path);
    }

    #[test]
    fn active_lists_running_and_recent_finished() {
        let (db, path) = test_db();
        let a = create(&db, "Auto-download", "BBCA", "/x");
        let b = create(&db, "Auto-download", "BBRI", "/y");
        finish(&db, &b, Some("boom".into()));
        let ids: Vec<String> = active(&db).into_iter().map(|j| j.id).collect();
        assert!(ids.contains(&a));
        assert!(ids.contains(&b));
        cleanup(&path);
    }
}
