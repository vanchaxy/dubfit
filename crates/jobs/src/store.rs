//! Persisted job records: a `jobs` table in the project database.

use std::path::Path;
use std::sync::Mutex;

use rusqlite::{Connection, params};

use crate::{JobId, JobLog, JobRecord, JobState, now};

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("job store: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("job store: {0}")]
    Json(#[from] serde_json::Error),
}

/// Where job records live.
pub trait JobStore: Send + Sync {
    fn save(&self, record: &JobRecord) -> Result<(), StoreError>;
    /// All records, oldest first.
    fn list(&self) -> Result<Vec<JobRecord>, StoreError>;
    fn max_id(&self) -> Result<Option<JobId>, StoreError>;
    /// Saves a job's tool log (stores without logs ignore it).
    fn save_log(&self, _log: &JobLog) -> Result<(), StoreError> {
        Ok(())
    }
    fn load_log(&self, _id: JobId) -> Result<Option<JobLog>, StoreError> {
        Ok(None)
    }
}

/// Tool logs kept per project (the newest jobs').
pub const KEPT_LOGS: i64 = 200;

/// The `jobs` table of a project file (`Name.dubfit`), on its own
/// connection (WAL lets it share the file with the project's).
pub struct SqliteJobStore {
    conn: Mutex<Connection>,
}

const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS jobs (
    id INTEGER PRIMARY KEY,
    kind TEXT NOT NULL,
    state TEXT NOT NULL,
    ts INTEGER NOT NULL,
    record_json TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS job_logs (
    job_id INTEGER PRIMARY KEY,
    ts INTEGER NOT NULL,
    log_json TEXT NOT NULL);";

impl SqliteJobStore {
    /// Opens (and creates) the table. Records left `queued` or `running`
    /// by a process that is gone become `interrupted`.
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.busy_timeout(std::time::Duration::from_secs(30))?;
        conn.execute_batch(SCHEMA)?;
        let s = Self {
            conn: Mutex::new(conn),
        };
        Ok(s)
    }

    /// Marks unfinished records of processes that are gone as interrupted
    /// (call when a process opens the project). Liveness comes from
    /// [`tools::process_alive`]; where it is unknown, only records of the
    /// current process id (a previous run that reused it, or this one
    /// before it submitted anything) are left alone.
    pub fn mark_interrupted(&self) -> Result<usize, StoreError> {
        let me = std::process::id();
        let mut n = 0;
        for mut r in self.list()? {
            let gone = r.owner_pid != me && tools::process_alive(r.owner_pid) != Some(true);
            if !r.state.is_finished() && gone {
                r.state = JobState::Interrupted;
                r.message = "interrupted: the process that ran it stopped".into();
                r.finished_ts = Some(now());
                self.save(&r)?;
                n += 1;
            }
        }
        Ok(n)
    }

    fn conn(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl JobStore for SqliteJobStore {
    fn save(&self, r: &JobRecord) -> Result<(), StoreError> {
        let state = serde_json::to_value(r.state)?;
        self.conn().execute(
            "INSERT OR REPLACE INTO jobs(id, kind, state, ts, record_json) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                r.id,
                r.kind,
                state.as_str().unwrap_or(""),
                now(),
                serde_json::to_string(r)?
            ],
        )?;
        Ok(())
    }

    fn list(&self) -> Result<Vec<JobRecord>, StoreError> {
        let c = self.conn();
        let mut stmt = c.prepare("SELECT record_json FROM jobs ORDER BY id")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for j in rows {
            out.push(serde_json::from_str(&j?)?);
        }
        Ok(out)
    }

    fn max_id(&self) -> Result<Option<JobId>, StoreError> {
        Ok(self
            .conn()
            .query_row("SELECT MAX(id) FROM jobs", [], |r| r.get(0))?)
    }

    fn save_log(&self, log: &JobLog) -> Result<(), StoreError> {
        let c = self.conn();
        c.execute(
            "INSERT OR REPLACE INTO job_logs(job_id, ts, log_json) VALUES (?1, ?2, ?3)",
            params![log.job, now(), serde_json::to_string(log)?],
        )?;
        c.execute(
            "DELETE FROM job_logs WHERE job_id NOT IN (SELECT job_id FROM job_logs ORDER BY job_id DESC LIMIT ?1)",
            params![KEPT_LOGS],
        )?;
        Ok(())
    }

    fn load_log(&self, id: JobId) -> Result<Option<JobLog>, StoreError> {
        let c = self.conn();
        let mut st = c.prepare("SELECT log_json FROM job_logs WHERE job_id = ?1")?;
        let mut rows = st.query(params![id])?;
        Ok(match rows.next()? {
            Some(r) => Some(serde_json::from_str(&r.get::<_, String>(0)?)?),
            None => None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_logs_of_the_newest_200_jobs() {
        let d = tempfile::tempdir().unwrap();
        let s = SqliteJobStore::open(&d.path().join("p.dubfit")).unwrap();
        for id in 1..=230 {
            let mut l = JobLog::new(id);
            let r = l.start("ffmpeg", "ffmpeg -version");
            l.line(r, "out", "ffmpeg version 8");
            s.save_log(&l).unwrap();
        }
        assert!(s.load_log(30).unwrap().is_none());
        let l = s.load_log(31).unwrap().unwrap();
        assert_eq!(l.runs[0].lines[0].text, "ffmpeg version 8");
        let n: i64 = s
            .conn()
            .query_row("SELECT COUNT(*) FROM job_logs", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, KEPT_LOGS);
    }
}
