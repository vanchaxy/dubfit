//! The `Name.dubfit` SQLite project file.
//!
//! Tables: `meta`, `sources`, `history_nodes`, `snapshots`, `artifacts`.
//! WAL mode; every op is one transaction (implicit autosave). History is a
//! tree: undo moves HEAD to the parent and remembers the child, redo
//! follows the last-used child, a new op after undo starts a branch, and
//! revert jumps to any node. A node's state is rebuilt from the nearest
//! snapshot plus a replay; snapshots are written every
//! [`SNAPSHOT_EVERY`] ops of depth and at every labelled node.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::error::ProjectError;
use crate::state::{Actor, Op, ProjectState};

pub type NodeId = i64;

/// Depth interval between automatic snapshots.
pub const SNAPSHOT_EVERY: i64 = 50;

/// Schema 2 adds `history_nodes.batch`; schema 3 is the
/// multi-track state (old snapshots are dropped and replayed). Older files
/// are migrated on open.
const SCHEMA_VERSION: &str = "3";

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS sources (
    id INTEGER PRIMARY KEY, path TEXT NOT NULL, hash TEXT, info_json TEXT);
CREATE TABLE IF NOT EXISTS history_nodes (
    id INTEGER PRIMARY KEY,
    parent INTEGER REFERENCES history_nodes(id),
    op_json TEXT NOT NULL,
    actor TEXT NOT NULL,
    ts INTEGER NOT NULL,
    label TEXT,
    depth INTEGER NOT NULL,
    last_child INTEGER,
    batch TEXT);
CREATE INDEX IF NOT EXISTS history_parent ON history_nodes(parent);
CREATE TABLE IF NOT EXISTS snapshots (node_id INTEGER PRIMARY KEY, state_blob BLOB NOT NULL);
CREATE TABLE IF NOT EXISTS artifacts (
    key TEXT PRIMARY KEY, kind TEXT NOT NULL, path TEXT NOT NULL, inputs_hash TEXT);
";

/// One history node as listed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NodeInfo {
    pub id: NodeId,
    pub parent: Option<NodeId>,
    pub actor: Actor,
    pub ts: i64,
    pub label: Option<String>,
    pub depth: i64,
    pub summary: String,
    pub is_head: bool,
    /// On the path from the root to HEAD.
    pub on_head_path: bool,
    pub has_snapshot: bool,
    /// Batch the node belongs to (an MCP session or an explicit batch), so
    /// a whole batch can be reverted at once.
    #[serde(default)]
    pub batch: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Artifact {
    pub key: String,
    pub kind: String,
    pub path: PathBuf,
    pub inputs_hash: Option<String>,
}

pub struct Project {
    conn: Connection,
    path: PathBuf,
    head: NodeId,
    state: ProjectState,
}

/// `file:` URI of `path` opened immutable (no locks, no `-wal` / `-shm`
/// files): `/` separators, a leading `/` before a drive letter, and `%`,
/// `?`, `#` and spaces percent-encoded.
fn immutable_uri(path: &Path) -> String {
    let mut p = path.to_string_lossy().replace('\\', "/");
    if p.as_bytes().get(1) == Some(&b':') {
        p.insert(0, '/');
    } else if p.starts_with("//") {
        p.insert_str(0, "//");
    }
    let mut out = String::from("file:");
    for c in p.chars() {
        match c {
            '%' => out.push_str("%25"),
            '?' => out.push_str("%3F"),
            '#' => out.push_str("%23"),
            ' ' => out.push_str("%20"),
            c => out.push(c),
        }
    }
    out.push_str("?immutable=1");
    out
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

impl Project {
    /// Creates a new project file. Fails if it exists.
    pub fn create(path: &Path) -> Result<Self, ProjectError> {
        if path.exists() {
            return Err(ProjectError::Exists(path.to_owned()));
        }
        let conn = Connection::open(path)?;
        Self::init_conn(&conn)?;
        conn.execute_batch(SCHEMA)?;
        let tx = conn.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO meta(key, value) VALUES ('schema', ?1), ('head', '1')",
            params![SCHEMA_VERSION],
        )?;
        let state = ProjectState::default();
        tx.execute(
            "INSERT INTO history_nodes(id, parent, op_json, actor, ts, label, depth)
             VALUES (1, NULL, ?1, 'auto', ?2, 'created', 0)",
            params![serde_json::to_string(&Op::Init)?, now()],
        )?;
        tx.execute(
            "INSERT INTO snapshots(node_id, state_blob) VALUES (1, ?1)",
            params![serde_json::to_vec(&state)?],
        )?;
        tx.commit()?;
        Ok(Self {
            conn,
            path: path.to_owned(),
            head: 1,
            state,
        })
    }

    /// Opens an existing project (crash recovery = reopening).
    pub fn open(path: &Path) -> Result<Self, ProjectError> {
        if !path.is_file() {
            return Err(ProjectError::NotFound(path.to_owned()));
        }
        let conn = Connection::open(path)?;
        Self::init_conn(&conn)?;
        let schema: Option<String> = conn
            .query_row("SELECT value FROM meta WHERE key='schema'", [], |r| {
                r.get(0)
            })
            .optional()?;
        match schema.as_deref() {
            Some(SCHEMA_VERSION) => {}
            Some(v @ ("1" | "2")) => {
                let tx = conn.unchecked_transaction()?;
                if v == "1" {
                    tx.execute_batch("ALTER TABLE history_nodes ADD COLUMN batch TEXT;")?;
                }
                // Schema 3: the state is sources + pool + layout + per-track
                // fits. Old snapshots hold the single-dub state, so they are
                // dropped and the history is replayed from the root: the old
                // ops (`SetSources`, track-less fit ops) still apply, onto the
                // project's default fit. The sources are probed on open
                // (`Op::MigrateLegacy`, by the core).
                tx.execute("DELETE FROM snapshots", [])?;
                tx.execute(
                    "INSERT INTO snapshots(node_id, state_blob) VALUES (1, ?1)",
                    params![serde_json::to_vec(&ProjectState::default())?],
                )?;
                tx.execute(
                    "INSERT OR REPLACE INTO meta(key, value) VALUES ('migrated_from_schema', ?1)",
                    params![v],
                )?;
                tx.execute(
                    "UPDATE meta SET value=?1 WHERE key='schema'",
                    params![SCHEMA_VERSION],
                )?;
                tx.commit()?;
            }
            _ => return Err(ProjectError::Schema(schema.unwrap_or_default())),
        }
        let head: String =
            conn.query_row("SELECT value FROM meta WHERE key='head'", [], |r| r.get(0))?;
        let head: NodeId = head
            .parse()
            .map_err(|_| ProjectError::Corrupt(format!("bad head {head}")))?;
        let mut p = Self {
            conn,
            path: path.to_owned(),
            head,
            state: ProjectState::default(),
        };
        p.state = p.state_at(head)?;
        Ok(p)
    }

    /// Opens a project to look at it, never writing: the file is opened
    /// read only — immutable when no `-wal` file is beside it, so no `-wal`
    /// or `-shm` file is made either — and nothing is migrated: an older
    /// schema is [`ProjectError::OldFormat`]. Ops on it fail.
    pub fn open_read_only(path: &Path) -> Result<Self, ProjectError> {
        use rusqlite::OpenFlags;
        if !path.is_file() {
            return Err(ProjectError::NotFound(path.to_owned()));
        }
        let mut wal = path.as_os_str().to_owned();
        wal.push("-wal");
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let conn = if Path::new(&wal).exists() {
            // Open elsewhere (or not closed cleanly): the WAL holds the
            // newest nodes, read through it without checkpointing.
            Connection::open_with_flags(path, flags)?
        } else {
            // A path the URI can't name (a share) opens read only as it is.
            Connection::open_with_flags(immutable_uri(path), flags | OpenFlags::SQLITE_OPEN_URI)
                .or_else(|_| Connection::open_with_flags(path, flags))?
        };
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        let schema: Option<String> = conn
            .query_row("SELECT value FROM meta WHERE key='schema'", [], |r| {
                r.get(0)
            })
            .optional()?;
        match schema.as_deref() {
            Some(SCHEMA_VERSION) => {}
            Some(v @ ("1" | "2")) => return Err(ProjectError::OldFormat(v.to_string())),
            _ => return Err(ProjectError::Schema(schema.unwrap_or_default())),
        }
        let head: String =
            conn.query_row("SELECT value FROM meta WHERE key='head'", [], |r| r.get(0))?;
        let head: NodeId = head
            .parse()
            .map_err(|_| ProjectError::Corrupt(format!("bad head {head}")))?;
        let mut p = Self {
            conn,
            path: path.to_owned(),
            head,
            state: ProjectState::default(),
        };
        p.state = p.state_at(head)?;
        Ok(p)
    }

    fn init_conn(conn: &Connection) -> Result<(), ProjectError> {
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        // Jobs and front ends may hold several connections to one file.
        conn.busy_timeout(std::time::Duration::from_secs(30))?;
        Ok(())
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// `Name.dubfit.cache/` next to the project file.
    pub fn cache_dir(&self) -> PathBuf {
        let mut s = self.path.as_os_str().to_owned();
        s.push(".cache");
        PathBuf::from(s)
    }

    pub fn head(&self) -> NodeId {
        self.head
    }

    pub fn state(&self) -> &ProjectState {
        &self.state
    }

    pub fn journal_mode(&self) -> Result<String, ProjectError> {
        Ok(self
            .conn
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))?)
    }

    /// Applies `op` on top of HEAD as a new child node and moves HEAD.
    pub fn apply(
        &mut self,
        op: Op,
        actor: Actor,
        label: Option<&str>,
    ) -> Result<NodeId, ProjectError> {
        self.apply_in(op, actor, label, None)
    }

    /// Re-reads HEAD from the file (another connection — a job or another
    /// front end — may have moved it). Returns true when it changed.
    pub fn sync_head(&mut self) -> Result<bool, ProjectError> {
        let head: String =
            self.conn
                .query_row("SELECT value FROM meta WHERE key='head'", [], |r| r.get(0))?;
        let head: NodeId = head
            .parse()
            .map_err(|_| ProjectError::Corrupt(format!("bad head {head}")))?;
        if head == self.head {
            return Ok(false);
        }
        self.state = self.state_at(head)?;
        self.head = head;
        Ok(true)
    }

    /// As [`apply`](Self::apply), recording the node as part of `batch`.
    /// The op always lands on the HEAD stored in the file.
    pub fn apply_in(
        &mut self,
        op: Op,
        actor: Actor,
        label: Option<&str>,
        batch: Option<&str>,
    ) -> Result<NodeId, ProjectError> {
        // The write lock is taken before HEAD is read, so parallel jobs
        // (per-track analyses) append one after the other instead of
        // forking history from the same HEAD.
        self.conn.execute_batch("BEGIN IMMEDIATE")?;
        match self.apply_locked(&op, actor, label, batch) {
            Ok((id, next)) => {
                self.conn.execute_batch("COMMIT")?;
                self.head = id;
                self.state = next;
                Ok(id)
            }
            Err(e) => {
                let _ = self.conn.execute_batch("ROLLBACK");
                // HEAD may have been re-read inside the failed transaction.
                let _ = self.sync_head();
                Err(e)
            }
        }
    }

    fn apply_locked(
        &mut self,
        op: &Op,
        actor: Actor,
        label: Option<&str>,
        batch: Option<&str>,
    ) -> Result<(NodeId, ProjectState), ProjectError> {
        self.sync_head()?;
        let next = op.apply(&self.state)?;
        let depth: i64 = self.conn.query_row(
            "SELECT depth FROM history_nodes WHERE id=?1",
            [self.head],
            |r| r.get::<_, i64>(0),
        )? + 1;
        self.conn.execute(
            "INSERT INTO history_nodes(parent, op_json, actor, ts, label, depth, batch)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                self.head,
                serde_json::to_string(op)?,
                actor.as_str(),
                now(),
                label,
                depth,
                batch
            ],
        )?;
        let id = self.conn.last_insert_rowid();
        self.conn.execute(
            "UPDATE history_nodes SET last_child=?1 WHERE id=?2",
            params![id, self.head],
        )?;
        if label.is_some() || depth % SNAPSHOT_EVERY == 0 {
            self.conn.execute(
                "INSERT OR REPLACE INTO snapshots(node_id, state_blob) VALUES (?1, ?2)",
                params![id, serde_json::to_vec(&next)?],
            )?;
        }
        self.conn.execute(
            "UPDATE meta SET value=?1 WHERE key='head'",
            params![id.to_string()],
        )?;
        Ok((id, next))
    }

    fn set_head(&mut self, id: NodeId) -> Result<(), ProjectError> {
        let state = self.state_at(id)?;
        self.conn.execute(
            "UPDATE meta SET value=?1 WHERE key='head'",
            params![id.to_string()],
        )?;
        self.head = id;
        self.state = state;
        Ok(())
    }

    fn parent_of(&self, id: NodeId) -> Result<Option<NodeId>, ProjectError> {
        self.conn
            .query_row("SELECT parent FROM history_nodes WHERE id=?1", [id], |r| {
                r.get::<_, Option<NodeId>>(0)
            })
            .optional()?
            .ok_or(ProjectError::NoNode(id))
    }

    /// Moves HEAD to its parent, remembering this child for redo. Returns
    /// the new HEAD, or None at the root.
    pub fn undo(&mut self) -> Result<Option<NodeId>, ProjectError> {
        self.sync_head()?;
        let Some(parent) = self.parent_of(self.head)? else {
            return Ok(None);
        };
        self.conn.execute(
            "UPDATE history_nodes SET last_child=?1 WHERE id=?2",
            params![self.head, parent],
        )?;
        self.set_head(parent)?;
        Ok(Some(parent))
    }

    /// Moves HEAD to the last-used child. None if HEAD is a leaf.
    pub fn redo(&mut self) -> Result<Option<NodeId>, ProjectError> {
        self.sync_head()?;
        let child: Option<NodeId> = self.conn.query_row(
            "SELECT last_child FROM history_nodes WHERE id=?1",
            [self.head],
            |r| r.get(0),
        )?;
        match child {
            Some(c) => {
                self.set_head(c)?;
                Ok(Some(c))
            }
            None => Ok(None),
        }
    }

    /// Sets HEAD to any node.
    pub fn revert(&mut self, id: NodeId) -> Result<(), ProjectError> {
        self.parent_of(id)?;
        self.set_head(id)
    }

    /// Nodes of `batch`, in id order.
    pub fn batch_nodes(&self, batch: &str) -> Result<Vec<NodeId>, ProjectError> {
        let mut stmt = self
            .conn
            .prepare("SELECT id FROM history_nodes WHERE batch=?1 ORDER BY id")?;
        let ids = stmt
            .query_map([batch], |r| r.get(0))?
            .collect::<Result<Vec<NodeId>, _>>()?;
        Ok(ids)
    }

    /// Reverts a whole batch: HEAD moves to the parent of the batch's
    /// shallowest node (nothing is deleted; the batch stays a branch that
    /// `revert(node)` can return to). Returns the new HEAD.
    pub fn revert_batch(&mut self, batch: &str) -> Result<NodeId, ProjectError> {
        let first: Option<(NodeId, Option<NodeId>)> = self
            .conn
            .query_row(
                "SELECT id, parent FROM history_nodes WHERE batch=?1 ORDER BY depth, id LIMIT 1",
                [batch],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let (id, parent) = first
            .ok_or_else(|| ProjectError::Op(format!("no history nodes in batch '{batch}'")))?;
        let target = parent.ok_or_else(|| {
            ProjectError::Op(format!("batch '{batch}' starts at the root node {id}"))
        })?;
        self.set_head(target)?;
        Ok(target)
    }

    /// The underlying SQLite file's connection, for tables owned by other
    /// crates (`jobs`). Use with care: history tables belong to `Project`.
    pub fn connection(&self) -> &Connection {
        &self.conn
    }

    /// Labels HEAD and snapshots it.
    pub fn checkpoint(&mut self, label: &str) -> Result<(), ProjectError> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "UPDATE history_nodes SET label=?1 WHERE id=?2",
            params![label, self.head],
        )?;
        tx.execute(
            "INSERT OR REPLACE INTO snapshots(node_id, state_blob) VALUES (?1, ?2)",
            params![self.head, serde_json::to_vec(&self.state)?],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Rebuilds the state at `id`: nearest snapshot on the path to the
    /// root, then a replay of the ops below it.
    pub fn state_at(&self, id: NodeId) -> Result<ProjectState, ProjectError> {
        let mut ops: Vec<Op> = Vec::new();
        let mut cur = Some(id);
        while let Some(n) = cur {
            let snap: Option<Vec<u8>> = self
                .conn
                .query_row(
                    "SELECT state_blob FROM snapshots WHERE node_id=?1",
                    [n],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(blob) = snap {
                let mut s: ProjectState = serde_json::from_slice(&blob)?;
                s.migrate_review_options();
                for op in ops.iter().rev() {
                    s = op.apply(&s)?;
                }
                return Ok(s);
            }
            let (parent, op_json): (Option<NodeId>, String) = self
                .conn
                .query_row(
                    "SELECT parent, op_json FROM history_nodes WHERE id=?1",
                    [n],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?
                .ok_or(ProjectError::NoNode(n))?;
            ops.push(serde_json::from_str(&op_json)?);
            cur = parent;
        }
        Err(ProjectError::Corrupt(format!(
            "no snapshot above node {id}"
        )))
    }

    /// All nodes in id order.
    pub fn history(&self) -> Result<Vec<NodeInfo>, ProjectError> {
        let mut on_path = std::collections::HashSet::new();
        let mut cur = Some(self.head);
        while let Some(n) = cur {
            on_path.insert(n);
            cur = self.parent_of(n)?;
        }
        let mut stmt = self.conn.prepare(
            "SELECT h.id, h.parent, h.op_json, h.actor, h.ts, h.label, h.depth,
                    s.node_id IS NOT NULL, h.batch
             FROM history_nodes h LEFT JOIN snapshots s ON s.node_id = h.id
             ORDER BY h.id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, NodeId>(0)?,
                r.get::<_, Option<NodeId>>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, Option<String>>(5)?,
                r.get::<_, i64>(6)?,
                r.get::<_, bool>(7)?,
                r.get::<_, Option<String>>(8)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, parent, op_json, actor, ts, label, depth, snap, batch) = row?;
            let op: Op = serde_json::from_str(&op_json)?;
            out.push(NodeInfo {
                id,
                parent,
                actor: Actor::parse(&actor).unwrap_or(Actor::User),
                ts,
                label,
                depth,
                summary: op.summary(),
                is_head: id == self.head,
                on_head_path: on_path.contains(&id),
                has_snapshot: snap,
                batch,
            });
        }
        Ok(out)
    }

    pub fn children(&self, id: NodeId) -> Result<Vec<NodeId>, ProjectError> {
        let mut stmt = self
            .conn
            .prepare("SELECT id FROM history_nodes WHERE parent=?1 ORDER BY id")?;
        let ids = stmt
            .query_map([id], |r| r.get(0))?
            .collect::<Result<Vec<NodeId>, _>>()?;
        Ok(ids)
    }

    pub fn meta(&self, key: &str) -> Result<Option<String>, ProjectError> {
        Ok(self
            .conn
            .query_row("SELECT value FROM meta WHERE key=?1", [key], |r| r.get(0))
            .optional()?)
    }

    pub fn set_meta(&self, key: &str, value: &str) -> Result<(), ProjectError> {
        if key == "head" || key == "schema" {
            return Err(ProjectError::Op(format!("meta key '{key}' is reserved")));
        }
        self.conn.execute(
            "INSERT OR REPLACE INTO meta(key, value) VALUES (?1, ?2)",
            params![key, value],
        )?;
        Ok(())
    }

    /// Records a source file (path, hash, probe JSON). Returns its id.
    pub fn put_source(
        &self,
        path: &Path,
        hash: Option<&str>,
        info_json: Option<&str>,
    ) -> Result<i64, ProjectError> {
        let p = path.to_string_lossy();
        if let Some(id) = self
            .conn
            .query_row("SELECT id FROM sources WHERE path=?1", [&p], |r| {
                r.get::<_, i64>(0)
            })
            .optional()?
        {
            self.conn.execute(
                "UPDATE sources SET hash=?1, info_json=?2 WHERE id=?3",
                params![hash, info_json, id],
            )?;
            return Ok(id);
        }
        self.conn.execute(
            "INSERT INTO sources(path, hash, info_json) VALUES (?1, ?2, ?3)",
            params![p, hash, info_json],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn put_artifact(&self, a: &Artifact) -> Result<(), ProjectError> {
        self.conn.execute(
            "INSERT OR REPLACE INTO artifacts(key, kind, path, inputs_hash) VALUES (?1, ?2, ?3, ?4)",
            params![a.key, a.kind, a.path.to_string_lossy(), a.inputs_hash],
        )?;
        Ok(())
    }

    pub fn artifact(&self, key: &str) -> Result<Option<Artifact>, ProjectError> {
        Ok(self
            .conn
            .query_row(
                "SELECT key, kind, path, inputs_hash FROM artifacts WHERE key=?1",
                [key],
                |r| {
                    Ok(Artifact {
                        key: r.get(0)?,
                        kind: r.get(1)?,
                        path: PathBuf::from(r.get::<_, String>(2)?),
                        inputs_hash: r.get(3)?,
                    })
                },
            )
            .optional()?)
    }
}
