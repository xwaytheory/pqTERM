//! Canonical Session Hub core — durable session store for every CLI engine.
//!
//! SQLite (WAL + FTS5 bundled) with strict per-`workspace_id` isolation. One
//! `thread` survives engine switches (`opencode -> codebuddy -> pi -> grok -> omp`);
//! each engine run is a `segment` (native transcript or `pty_fallback`), turns are
//! `events` with idempotent `dedup_key`, and `briefs`/`plans` carry the handoff state.

use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

pub const SCHEMA_VERSION: i64 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SegmentSource {
    Native,
    PtyFallback,
}

impl SegmentSource {
    pub fn as_str(&self) -> &'static str {
        match self {
            SegmentSource::Native => "native",
            SegmentSource::PtyFallback => "pty_fallback",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "native" => Some(SegmentSource::Native),
            "pty_fallback" => Some(SegmentSource::PtyFallback),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EventRole {
    User,
    Assistant,
    Tool,
    System,
}

impl EventRole {
    pub fn as_str(&self) -> &'static str {
        match self {
            EventRole::User => "user",
            EventRole::Assistant => "assistant",
            EventRole::Tool => "tool",
            EventRole::System => "system",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "user" => Some(EventRole::User),
            "assistant" => Some(EventRole::Assistant),
            "tool" => Some(EventRole::Tool),
            "system" => Some(EventRole::System),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Thread {
    pub id: String,
    pub workspace_id: String,
    pub cwd: String,
    pub title: String,
    pub active_engine: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Segment {
    pub id: String,
    pub thread_id: String,
    pub pane_id: Option<String>,
    pub engine: String,
    pub cli_handle: Option<String>,
    pub source: SegmentSource,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub end_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    pub id: i64,
    pub thread_id: String,
    pub segment_id: Option<String>,
    pub engine: String,
    pub role: EventRole,
    pub text: String,
    pub failed: bool,
    pub source: String,
    pub dedup_key: Option<String>,
    pub created_at: i64,
}

/// Input for [`SessionStore::append_event`]. `dedup_key` makes writes idempotent.
#[derive(Debug, Clone)]
pub struct NewEvent<'a> {
    pub thread_id: &'a str,
    pub segment_id: Option<&'a str>,
    pub engine: &'a str,
    pub role: EventRole,
    pub text: &'a str,
    pub failed: bool,
    pub source: &'a str,
    pub dedup_key: Option<&'a str>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Brief {
    pub thread_id: String,
    pub goal: String,
    pub decisions: String,
    pub todos: String,
    pub failed_attempts: String,
    pub changed_files: String,
    pub plan_path: Option<String>,
    pub updated_at: i64,
}

impl Brief {
    pub fn empty(thread_id: &str) -> Self {
        Self {
            thread_id: thread_id.to_string(),
            goal: String::new(),
            decisions: String::new(),
            todos: String::new(),
            failed_attempts: String::new(),
            changed_files: String::new(),
            plan_path: None,
            updated_at: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanRecord {
    pub thread_id: String,
    pub path: String,
    pub updated_at: i64,
}

pub fn millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

const SCHEMA: &str = r#"
PRAGMA journal_mode = WAL;
PRAGMA foreign_keys = ON;
PRAGMA busy_timeout = 5000;

CREATE TABLE IF NOT EXISTS threads (
    id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL,
    cwd TEXT NOT NULL,
    title TEXT NOT NULL,
    active_engine TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_threads_ws_updated
    ON threads(workspace_id, updated_at DESC);

CREATE TABLE IF NOT EXISTS segments (
    id TEXT PRIMARY KEY,
    thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    pane_id TEXT,
    engine TEXT NOT NULL,
    cli_handle TEXT,
    source TEXT NOT NULL CHECK (source IN ('native','pty_fallback')),
    started_at INTEGER NOT NULL,
    ended_at INTEGER,
    end_reason TEXT
);
CREATE INDEX IF NOT EXISTS idx_segments_thread ON segments(thread_id, started_at);

CREATE TABLE IF NOT EXISTS events (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    segment_id TEXT REFERENCES segments(id) ON DELETE SET NULL,
    engine TEXT NOT NULL,
    role TEXT NOT NULL CHECK (role IN ('user','assistant','tool','system')),
    text TEXT NOT NULL,
    failed INTEGER NOT NULL DEFAULT 0,
    source TEXT NOT NULL DEFAULT 'native',
    dedup_key TEXT,
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_events_thread ON events(thread_id, id);
CREATE UNIQUE INDEX IF NOT EXISTS idx_events_dedup
    ON events(thread_id, dedup_key) WHERE dedup_key IS NOT NULL;

CREATE VIRTUAL TABLE IF NOT EXISTS events_fts USING fts5(
    text,
    content='events',
    content_rowid='id',
    tokenize='unicode61'
);

CREATE TRIGGER IF NOT EXISTS events_ai AFTER INSERT ON events BEGIN
    INSERT INTO events_fts(rowid, text) VALUES (new.id, new.text);
END;
CREATE TRIGGER IF NOT EXISTS events_ad AFTER DELETE ON events BEGIN
    INSERT INTO events_fts(events_fts, rowid, text) VALUES ('delete', old.id, old.text);
END;
CREATE TRIGGER IF NOT EXISTS events_au AFTER UPDATE ON events BEGIN
    INSERT INTO events_fts(events_fts, rowid, text) VALUES ('delete', old.id, old.text);
    INSERT INTO events_fts(rowid, text) VALUES (new.id, new.text);
END;

CREATE TABLE IF NOT EXISTS briefs (
    thread_id TEXT PRIMARY KEY REFERENCES threads(id) ON DELETE CASCADE,
    goal TEXT NOT NULL DEFAULT '',
    decisions TEXT NOT NULL DEFAULT '',
    todos TEXT NOT NULL DEFAULT '',
    failed_attempts TEXT NOT NULL DEFAULT '',
    changed_files TEXT NOT NULL DEFAULT '',
    plan_path TEXT,
    updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS plans (
    thread_id TEXT PRIMARY KEY REFERENCES threads(id) ON DELETE CASCADE,
    path TEXT NOT NULL,
    updated_at INTEGER NOT NULL
);
"#;

pub struct SessionStore {
    conn: Connection,
}

impl SessionStore {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, String> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
        }
        let conn = Connection::open(path).map_err(|e| e.to_string())?;
        Self::from_conn(conn)
    }

    pub fn open_in_memory() -> Result<Self, String> {
        let conn = Connection::open_in_memory().map_err(|e| e.to_string())?;
        Self::from_conn(conn)
    }

    fn from_conn(conn: Connection) -> Result<Self, String> {
        conn.execute_batch(SCHEMA).map_err(|e| e.to_string())?;
        Ok(Self { conn })
    }

    // ------------------------------------------------------------ threads

    pub fn create_thread(
        &self,
        workspace_id: &str,
        cwd: &str,
        title: &str,
    ) -> Result<Thread, String> {
        let id = Uuid::new_v4().to_string();
        let now = millis();
        let thread = Thread {
            id,
            workspace_id: workspace_id.to_string(),
            cwd: cwd.to_string(),
            title: title.to_string(),
            active_engine: None,
            created_at: now,
            updated_at: now,
        };
        self.conn
            .execute(
                "INSERT INTO threads (id, workspace_id, cwd, title, active_engine, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, NULL, ?5, ?6)",
                params![
                    thread.id,
                    thread.workspace_id,
                    thread.cwd,
                    thread.title,
                    thread.created_at,
                    thread.updated_at
                ],
            )
            .map_err(|e| e.to_string())?;
        Ok(thread)
    }

    /// Adopt a caller-chosen id (pane `session_id`): create when missing, verify
    /// workspace ownership when present. A thread never moves between workspaces.
    pub fn ensure_thread(
        &self,
        workspace_id: &str,
        cwd: &str,
        thread_id: &str,
        title: &str,
    ) -> Result<Thread, String> {
        if thread_id.trim().is_empty() {
            return Err("empty thread id".to_string());
        }
        if let Some(existing) = self
            .conn
            .query_row(
                "SELECT id, workspace_id, cwd, title, active_engine, created_at, updated_at
                 FROM threads WHERE id = ?1",
                params![thread_id],
                map_thread,
            )
            .optional()
            .map_err(|e| e.to_string())?
        {
            if existing.workspace_id != workspace_id {
                return Err("thread belongs to another workspace".to_string());
            }
            if existing.cwd != cwd {
                let _ = self.conn.execute(
                    "UPDATE threads SET cwd = ?1 WHERE id = ?2",
                    params![cwd, thread_id],
                );
            }
            return Ok(existing);
        }
        let now = millis();
        let thread = Thread {
            id: thread_id.to_string(),
            workspace_id: workspace_id.to_string(),
            cwd: cwd.to_string(),
            title: if title.trim().is_empty() { "Sesja".to_string() } else { title.to_string() },
            active_engine: None,
            created_at: now,
            updated_at: now,
        };
        self.conn
            .execute(
                "INSERT INTO threads (id, workspace_id, cwd, title, active_engine, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, NULL, ?5, ?6)",
                params![
                    thread.id,
                    thread.workspace_id,
                    thread.cwd,
                    thread.title,
                    thread.created_at,
                    thread.updated_at
                ],
            )
            .map_err(|e| e.to_string())?;
        Ok(thread)
    }

    pub fn list_threads(&self, workspace_id: &str) -> Result<Vec<Thread>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, workspace_id, cwd, title, active_engine, created_at, updated_at
                 FROM threads WHERE workspace_id = ?1
                 ORDER BY updated_at DESC, rowid DESC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![workspace_id], map_thread)
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| e.to_string())?);
        }
        Ok(out)
    }

    pub fn get_thread(
        &self,
        workspace_id: &str,
        thread_id: &str,
    ) -> Result<Option<Thread>, String> {
        self.conn
            .query_row(
                "SELECT id, workspace_id, cwd, title, active_engine, created_at, updated_at
                 FROM threads WHERE id = ?1 AND workspace_id = ?2",
                params![thread_id, workspace_id],
                map_thread,
            )
            .optional()
            .map_err(|e| e.to_string())
    }

    pub fn set_active_engine(
        &self,
        workspace_id: &str,
        thread_id: &str,
        engine: &str,
    ) -> Result<bool, String> {
        let now = millis();
        let n = self
            .conn
            .execute(
                "UPDATE threads SET active_engine = ?1, updated_at = ?2
                 WHERE id = ?3 AND workspace_id = ?4",
                params![engine, now, thread_id, workspace_id],
            )
            .map_err(|e| e.to_string())?;
        Ok(n > 0)
    }

    pub fn rename_thread(
        &self,
        workspace_id: &str,
        thread_id: &str,
        title: &str,
    ) -> Result<bool, String> {
        let now = millis();
        let n = self
            .conn
            .execute(
                "UPDATE threads SET title = ?1, updated_at = ?2
                 WHERE id = ?3 AND workspace_id = ?4",
                params![title, now, thread_id, workspace_id],
            )
            .map_err(|e| e.to_string())?;
        Ok(n > 0)
    }

    pub fn delete_thread(&self, workspace_id: &str, thread_id: &str) -> Result<bool, String> {
                // Only delete when the thread belongs to this workspace.
        let Some(_thread) = self.get_thread(workspace_id, thread_id)? else {
            return Ok(false);
        };
        // Delete events explicitly first so the `events_ad` trigger removes their
        // FTS rows exactly once (cascade delete would skip or duplicate that).
        self.conn
            .execute(
                "DELETE FROM events WHERE thread_id = ?1",
                params![thread_id],
            )
            .map_err(|e| e.to_string())?;
        let n = self
            .conn
            .execute(
                "DELETE FROM threads WHERE id = ?1 AND workspace_id = ?2",
                params![thread_id, workspace_id],
            )
            .map_err(|e| e.to_string())?;
        Ok(n > 0)
    }

    // ------------------------------------------------------------ segments

    pub fn start_segment(
        &self,
        thread_id: &str,
        pane_id: Option<&str>,
        engine: &str,
        cli_handle: Option<&str>,
        source: SegmentSource,
    ) -> Result<Segment, String> {
        let id = Uuid::new_v4().to_string();
        let now = millis();
        let seg = Segment {
            id,
            thread_id: thread_id.to_string(),
            pane_id: pane_id.map(|s| s.to_string()),
            engine: engine.to_string(),
            cli_handle: cli_handle.map(|s| s.to_string()),
            source,
            started_at: now,
            ended_at: None,
            end_reason: None,
        };
        self.conn
            .execute(
                "INSERT INTO segments (id, thread_id, pane_id, engine, cli_handle, source, started_at, ended_at, end_reason)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, NULL, NULL)",
                params![
                    seg.id,
                    seg.thread_id,
                    seg.pane_id,
                    seg.engine,
                    seg.cli_handle,
                    seg.source.as_str(),
                    seg.started_at
                ],
            )
            .map_err(|e| e.to_string())?;
        let _ = self.conn.execute(
            "UPDATE threads SET updated_at = ?1 WHERE id = ?2",
            params![now, thread_id],
        );
        Ok(seg)
    }

    pub fn end_segment(&self, segment_id: &str, reason: &str) -> Result<bool, String> {
        let now = millis();
        let n = self
            .conn
            .execute(
                "UPDATE segments SET ended_at = ?1, end_reason = ?2 WHERE id = ?3",
                params![now, reason, segment_id],
            )
            .map_err(|e| e.to_string())?;
        Ok(n > 0)
    }

    pub fn list_segments(&self, thread_id: &str) -> Result<Vec<Segment>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, thread_id, pane_id, engine, cli_handle, source, started_at, ended_at, end_reason
                 FROM segments WHERE thread_id = ?1 ORDER BY started_at ASC, rowid ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![thread_id], map_segment)
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| e.to_string())?);
        }
        Ok(out)
    }

    pub fn update_segment_handle(
        &self,
        segment_id: &str,
        handle: Option<&str>,
    ) -> Result<bool, String> {
        let n = self
            .conn
            .execute(
                "UPDATE segments SET cli_handle = ?1 WHERE id = ?2",
                params![handle, segment_id],
            )
            .map_err(|e| e.to_string())?;
        Ok(n > 0)
    }

    // ------------------------------------------------------------ events

    /// Append an event; a duplicate `(thread_id, dedup_key)` returns the existing id.
    pub fn append_event(&self, ev: &NewEvent<'_>) -> Result<i64, String> {
        let now = millis();
        let inserted = self
            .conn
            .execute(
                "INSERT OR IGNORE INTO events
                    (thread_id, segment_id, engine, role, text, failed, source, dedup_key, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    ev.thread_id,
                    ev.segment_id,
                    ev.engine,
                    ev.role.as_str(),
                    ev.text,
                    if ev.failed { 1 } else { 0 },
                    ev.source,
                    ev.dedup_key,
                    now
                ],
            )
            .map_err(|e| e.to_string())?;
        if inserted > 0 {
            let id = self.conn.last_insert_rowid();
            let _ = self.conn.execute(
                "UPDATE threads SET updated_at = ?1 WHERE id = ?2",
                params![now, ev.thread_id],
            );
            return Ok(id);
        }
        // Ignored: either a duplicate dedup_key or an FK rejection.
        if let Some(key) = ev.dedup_key {
            if let Some(id) = self
                .conn
                .query_row(
                    "SELECT id FROM events WHERE thread_id = ?1 AND dedup_key = ?2",
                    params![ev.thread_id, key],
                    |r| r.get::<_, i64>(0),
                )
                .optional()
                .map_err(|e| e.to_string())?
            {
                return Ok(id);
            }
        }
        // No dedup hit: surface the foreign-key failure explicitly.
        let exists: Option<i64> = self
            .conn
            .query_row(
                "SELECT 1 FROM threads WHERE id = ?1",
                params![ev.thread_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        if exists.is_none() {
            return Err(format!("thread not found: {}", ev.thread_id));
        }
        Err("append_event rejected by constraints".to_string())
    }

    pub fn recent_events(&self, thread_id: &str, limit: usize) -> Result<Vec<Event>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, thread_id, segment_id, engine, role, text, failed, source, dedup_key, created_at
                 FROM events WHERE thread_id = ?1 ORDER BY id DESC LIMIT ?2",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![thread_id, limit as i64], map_event)
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| e.to_string())?);
        }
        out.reverse();
        Ok(out)
    }

    /// Full-text search inside one thread, scoped to `workspace_id`.
    pub fn search_events(
        &self,
        workspace_id: &str,
        thread_id: &str,
        query: &str,
        limit: usize,
    ) -> Result<Vec<Event>, String> {
        let Some(match_expr) = fts_query(query) else {
            return Ok(Vec::new());
        };
        let mut stmt = self
            .conn
            .prepare(
                "SELECT e.id, e.thread_id, e.segment_id, e.engine, e.role, e.text,
                        e.failed, e.source, e.dedup_key, e.created_at
                 FROM events_fts f
                 JOIN events e ON e.id = f.rowid
                 JOIN threads t ON t.id = e.thread_id
                 WHERE events_fts MATCH ?1 AND e.thread_id = ?2 AND t.workspace_id = ?3
                 ORDER BY bm25(events_fts), e.id
                 LIMIT ?4",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(
                params![match_expr, thread_id, workspace_id, limit as i64],
                map_event,
            )
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| e.to_string())?);
        }
        Ok(out)
    }

    /// Turns around a hit: `radius` events before and after `event_id`, scoped to workspace.
    pub fn window_events(
        &self,
        workspace_id: &str,
        thread_id: &str,
        event_id: i64,
        radius: usize,
    ) -> Result<Vec<Event>, String> {
        let owns: Option<i64> = self
            .conn
            .query_row(
                "SELECT 1 FROM threads WHERE id = ?1 AND workspace_id = ?2",
                params![thread_id, workspace_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        if owns.is_none() {
            return Ok(Vec::new());
        }
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, thread_id, segment_id, engine, role, text, failed, source, dedup_key, created_at
                 FROM events WHERE thread_id = ?1 ORDER BY id ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![thread_id], map_event)
            .map_err(|e| e.to_string())?;
        let mut all = Vec::new();
        for r in rows {
            all.push(r.map_err(|e| e.to_string())?);
        }
        let Some(pos) = all.iter().position(|e| e.id == event_id) else {
            return Ok(Vec::new());
        };
        let start = pos.saturating_sub(radius);
        let end = (pos + radius + 1).min(all.len());
        Ok(all[start..end].to_vec())
    }

    // ------------------------------------------------------------ brief / plan

    pub fn get_brief(&self, thread_id: &str) -> Result<Option<Brief>, String> {
        self.conn
            .query_row(
                "SELECT thread_id, goal, decisions, todos, failed_attempts, changed_files, plan_path, updated_at
                 FROM briefs WHERE thread_id = ?1",
                params![thread_id],
                |r| {
                    Ok(Brief {
                        thread_id: r.get(0)?,
                        goal: r.get(1)?,
                        decisions: r.get(2)?,
                        todos: r.get(3)?,
                        failed_attempts: r.get(4)?,
                        changed_files: r.get(5)?,
                        plan_path: r.get(6)?,
                        updated_at: r.get(7)?,
                    })
                },
            )
            .optional()
            .map_err(|e| e.to_string())
    }

    pub fn upsert_brief(&self, brief: &Brief) -> Result<(), String> {
        let now = millis();
        self.conn
            .execute(
                "INSERT INTO briefs (thread_id, goal, decisions, todos, failed_attempts, changed_files, plan_path, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT(thread_id) DO UPDATE SET
                    goal = excluded.goal,
                    decisions = excluded.decisions,
                    todos = excluded.todos,
                    failed_attempts = excluded.failed_attempts,
                    changed_files = excluded.changed_files,
                    plan_path = excluded.plan_path,
                    updated_at = excluded.updated_at",
                params![
                    brief.thread_id,
                    brief.goal,
                    brief.decisions,
                    brief.todos,
                    brief.failed_attempts,
                    brief.changed_files,
                    brief.plan_path,
                    now
                ],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn record_plan(
        &self,
        thread_id: &str,
        path: &str,
    ) -> Result<(), String> {
        let now = millis();
        self.conn
            .execute(
                "INSERT INTO plans (thread_id, path, updated_at) VALUES (?1, ?2, ?3)
                 ON CONFLICT(thread_id) DO UPDATE SET path = excluded.path, updated_at = excluded.updated_at",
                params![thread_id, path, now],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn get_plan(&self, thread_id: &str) -> Result<Option<PlanRecord>, String> {
        self.conn
            .query_row(
                "SELECT thread_id, path, updated_at FROM plans WHERE thread_id = ?1",
                params![thread_id],
                |r| {
                    Ok(PlanRecord {
                        thread_id: r.get(0)?,
                        path: r.get(1)?,
                        updated_at: r.get(2)?,
                    })
                },
            )
            .optional()
            .map_err(|e| e.to_string())
    }

    /// Compact Polish handoff brief (Markdown) for `target_engine`, budgeted to `max_chars`.
    pub fn build_handoff_brief(
        &self,
        thread_id: &str,
        target_engine: &str,
        git_changes: &[String],
        max_chars: usize,
    ) -> Result<String, String> {
        let thread: Option<Thread> = self
            .conn
            .query_row(
                "SELECT id, workspace_id, cwd, title, active_engine, created_at, updated_at
                 FROM threads WHERE id = ?1",
                params![thread_id],
                map_thread,
            )
            .optional()
            .map_err(|e| e.to_string())?;
        let Some(thread) = thread else {
            return Err(format!("thread not found: {thread_id}"));
        };
        let brief = self.get_brief(thread_id)?;
        let plan_record = self.get_plan(thread_id)?;
        let plan_path = plan_record
            .map(|p| p.path)
            .or_else(|| brief.as_ref().and_then(|b| b.plan_path.clone()))
            .unwrap_or_else(|| plan_path_for(&thread.cwd, thread_id).to_string_lossy().into_owned());
        let segments = self.list_segments(thread_id)?;
        let engines: Vec<String> = {
            let mut seen: Vec<String> = Vec::new();
            for s in &segments {
                if !seen.contains(&s.engine) {
                    seen.push(s.engine.clone());
                }
            }
            seen
        };
        let events = self.recent_events(thread_id, 12)?;

        let mut out = String::new();
        out.push_str(&format!("# Handoff — {}\n", thread.title));
        out.push_str(&format!(
            "Silnik docelowy: `{target_engine}` (dotychczas: {}).\n",
            if engines.is_empty() {
                "(brak)".to_string()
            } else {
                engines.join(" → ")
            }
        ));
        if let Some(b) = &brief {
            out.push_str(&format!(
                "Cel: {}\n",
                if b.goal.trim().is_empty() { "(brak)" } else { b.goal.trim() }
            ));
        } else {
            out.push_str("Cel: (brak)\n");
        }
        out.push_str(&format!("Plan: `{plan_path}`\n"));
        if let Some(b) = &brief {
            if !b.decisions.trim().is_empty() {
                out.push_str("\n## Decyzje\n");
                out.push_str(b.decisions.trim());
                out.push('\n');
            }
            if !b.todos.trim().is_empty() {
                out.push_str("\n## Do zrobienia\n");
                out.push_str(b.todos.trim());
                out.push('\n');
            }
            if !b.failed_attempts.trim().is_empty() {
                out.push_str("\n## Nieudane próby\n");
                out.push_str(b.failed_attempts.trim());
                out.push('\n');
            }
        }
        out.push_str("\n## Zmiany w repo (git status)\n```text\n");
        if git_changes.is_empty() {
            out.push_str("(czysto)\n");
        } else {
            let max_lines = 30;
            for line in git_changes.iter().take(max_lines) {
                out.push_str(line.trim_end());
                out.push('\n');
            }
            if git_changes.len() > max_lines {
                out.push_str(&format!("… (+{} linii)\n", git_changes.len() - max_lines));
            }
        }
        out.push_str("```\n");

        let failed_tools: Vec<&Event> = events
            .iter()
            .filter(|e| e.role == EventRole::Tool && e.failed)
            .collect();
        if !failed_tools.is_empty() {
            out.push_str("\n## Błędy narzędzi\n");
            for e in failed_tools.iter().rev().take(5) {
                out.push_str(&format!("- {}\n", clip_chars(e.text.trim(), 200)));
            }
        }

        out.push_str("\n## Ostatnie tury\n");
        let prose: Vec<&Event> = events
            .iter()
            .filter(|e| {
                (e.role == EventRole::User || e.role == EventRole::Assistant)
                    && !e.text.trim().is_empty()
            })
            .collect();
        if prose.is_empty() {
            out.push_str("_(brak)_\n");
        } else {
            for e in prose.iter().rev().take(4).rev() {
                let who = if e.role == EventRole::User {
                    "Użytkownik"
                } else {
                    "Asystent"
                };
                out.push_str(&format!(
                    "**{who}:** {}\n",
                    clip_chars(&e.text.replace('\n', " "), 400)
                ));
            }
        }
        out.push_str(&format!(
            "\nPamięć sesji: `pqterm memory search \"<fraza>\"` (oraz `pqterm memory window <event_id>`).\n"
        ));
        out.push_str(&format!(
            "Plan i pełny kontekst: `{plan_path}` oraz plik checkpointu sesji.\n"
        ));

        Ok(fit_chars(&out, max_chars))
    }
}

fn map_thread(r: &Row<'_>) -> rusqlite::Result<Thread> {
    Ok(Thread {
        id: r.get(0)?,
        workspace_id: r.get(1)?,
        cwd: r.get(2)?,
        title: r.get(3)?,
        active_engine: r.get(4)?,
        created_at: r.get(5)?,
        updated_at: r.get(6)?,
    })
}

fn map_segment(r: &Row<'_>) -> rusqlite::Result<Segment> {
    let source_s: String = r.get(5)?;
    Ok(Segment {
        id: r.get(0)?,
        thread_id: r.get(1)?,
        pane_id: r.get(2)?,
        engine: r.get(3)?,
        cli_handle: r.get(4)?,
        source: SegmentSource::parse(&source_s).unwrap_or(SegmentSource::Native),
        started_at: r.get(6)?,
        ended_at: r.get(7)?,
        end_reason: r.get(8)?,
    })
}

fn map_event(r: &Row<'_>) -> rusqlite::Result<Event> {
    let role_s: String = r.get(4)?;
    Ok(Event {
        id: r.get(0)?,
        thread_id: r.get(1)?,
        segment_id: r.get(2)?,
        engine: r.get(3)?,
        role: EventRole::parse(&role_s).unwrap_or(EventRole::System),
        text: r.get(5)?,
        failed: r.get::<_, i64>(6)? != 0,
        source: r.get(7)?,
        dedup_key: r.get(8)?,
        created_at: r.get(9)?,
    })
}

/// Sanitize untrusted text into a safe FTS5 MATCH expression.
///
/// Every token is reduced to Unicode alphanumerics and wrapped as `"token"*`;
/// quotes and FTS operators (`- * ( ) : NEAR ^`) never reach the parser.
pub fn fts_query(raw: &str) -> Option<String> {
    let tokens: Vec<String> = raw
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .take(16)
        .map(|t| format!("\"{t}\"*"))
        .collect();
    if tokens.is_empty() {
        None
    } else {
        Some(tokens.join(" "))
    }
}

/// `<cwd>/.pq/plans/<safe_thread_id>.md` — no path traversal is possible.
pub fn plan_path_for(cwd: impl AsRef<Path>, thread_id: &str) -> PathBuf {
    let safe: String = thread_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(64)
        .collect();
    let safe = if safe.is_empty() {
        "thread".to_string()
    } else {
        safe
    };
    cwd.as_ref()
        .join(".pq")
        .join("plans")
        .join(format!("{safe}.md"))
}

/// Clean a raw PTY chunk: strip ANSI/OSC sequences, resolve `\r` spinner redraws,
/// apply backspaces, drop control noise and collapse blank-line runs.
/// Content and Polish characters are preserved.
pub fn clean_pty_chunk(raw: &str) -> String {
    let stripped = strip_vt(raw);
    let mut lines: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut chars = stripped.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                    lines.push(cur.trim_end().to_string());
                    cur.clear();
                } else {
                    // Overwrite redraw (spinner / progress bar): keep final render.
                    cur.clear();
                }
            }
            '\n' => {
                lines.push(cur.trim_end().to_string());
                cur.clear();
            }
            '\t' => cur.push(' '),
            '\u{8}' => {
                cur.pop();
            }
            c if (c as u32) < 0x20 => {}
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        lines.push(cur.trim_end().to_string());
    }
    // Drop TUI decoration (box/block glyphs, spinner symbols) and collapse
    // repeated spinner tokens; lines that are only noise disappear.
    let lines: Vec<String> = lines
        .into_iter()
        .filter_map(|line| {
            let stripped: String = line.chars().filter(|c| !is_ui_noise_char(*c)).collect();
            let trimmed = stripped.trim();
            if trimmed.is_empty() {
                return if line.trim().is_empty() {
                    Some(String::new())
                } else {
                    None
                };
            }
            collapse_spinner_line(trimmed).map(|s| s.trim().to_string())
        })
        .collect();
    // Collapse runs of blank lines and trim outer blanks.
    let mut out: Vec<String> = Vec::new();
    let mut blank_run = 0usize;
    for line in lines {
        if line.trim().is_empty() {
            blank_run += 1;
            if blank_run <= 1 && !out.is_empty() {
                out.push(String::new());
            }
        } else {
            blank_run = 0;
            out.push(line);
        }
    }
    while out.last().is_some_and(|l| l.is_empty()) {
        out.pop();
    }
    out.join("\n")
}

fn is_ui_noise_char(c: char) -> bool {
    (0x2500..=0x259F).contains(&(c as u32)) || matches!(c, '△' | '▽' | '⎘')
}

/// Collapse repeated spinner tokens (`working...working...` → `working...`).
/// Returns `None` when the line is only spinner tokens (pure noise).
fn collapse_spinner_line(line: &str) -> Option<String> {
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    let mut has_content = false;
    let mut had_spinner = false;
    while i < chars.len() {
        if chars[i].is_alphabetic() {
            let start = i;
            let mut j = i + 1;
            while j < chars.len() && (chars[j].is_alphanumeric() || chars[j] == '_') {
                j += 1;
            }
            if j + 2 < chars.len() && chars[j] == '.' && chars[j + 1] == '.' && chars[j + 2] == '.' {
                let token: String = chars[start..j + 3].iter().collect();
                let mut k = j + 3;
                loop {
                    let mut m = k;
                    while m < chars.len() && chars[m] == ' ' {
                        m += 1;
                    }
                    if m >= chars.len() || !chars[m].is_alphabetic() {
                        break;
                    }
                    let mut n = m + 1;
                    while n < chars.len() && (chars[n].is_alphanumeric() || chars[n] == '_') {
                        n += 1;
                    }
                    if n + 2 < chars.len()
                        && chars[n] == '.'
                        && chars[n + 1] == '.'
                        && chars[n + 2] == '.'
                    {
                        let next: String = chars[m..n + 3].iter().collect();
                        if next == token {
                            k = n + 3;
                            continue;
                        }
                    }
                    break;
                }
                out.push_str(&token);
                had_spinner = true;
                i = k;
                continue;
            }
        }
        let c = chars[i];
        if !c.is_whitespace() {
            has_content = true;
        }
        out.push(c);
        i += 1;
    }
    if had_spinner && !has_content {
        None
    } else {
        Some(out)
    }
}

/// Strip ESC sequences (CSI, OSC, charset designators, single-char escapes).
pub(crate) fn strip_vt(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            // C1 CSI (U+009B) treated as ESC [
            if c == '\u{9b}' {
                for n in chars.by_ref() {
                    if ('\x40'..='\x7e').contains(&n) {
                        break;
                    }
                }
                continue;
            }
            out.push(c);
            continue;
        }
        match chars.peek().copied() {
            Some('[') => {
                chars.next();
                for n in chars.by_ref() {
                    if ('\x40'..='\x7e').contains(&n) {
                        break;
                    }
                }
            }
            Some(']') => {
                chars.next();
                while let Some(n) = chars.next() {
                    if n == '\x07' {
                        break;
                    }
                    if n == '\x1b' && chars.peek() == Some(&'\\') {
                        chars.next();
                        break;
                    }
                }
            }
            Some('P') | Some('^') | Some('_') | Some('X') => {
                chars.next();
                while let Some(n) = chars.next() {
                    if n == '\x1b' && chars.peek() == Some(&'\\') {
                        chars.next();
                        break;
                    }
                }
            }
            Some('(') | Some(')') | Some('*') | Some('+') | Some('#') => {
                chars.next();
                chars.next();
            }
            Some(_) => {
                chars.next();
            }
            None => {}
        }
    }
    out
}

fn clip_chars(text: &str, max: usize) -> String {
    let t = text.trim();
    if t.chars().count() > max {
        let mut s: String = t.chars().take(max).collect();
        s.push('…');
        s
    } else {
        t.to_string()
    }
}

fn fit_chars(text: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let suffix = "\n… (obcięto; pełny kontekst: pliki sesji pqTERM)";
    let suffix_len = suffix.chars().count();
    if max_chars <= suffix_len {
        return text.chars().take(max_chars).collect();
    }
    let keep = max_chars - suffix_len;
    let mut s: String = text.chars().take(keep).collect();
    s.push_str(suffix);
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev<'a>(
        thread_id: &'a str,
        engine: &'a str,
        role: EventRole,
        text: &'a str,
        dedup: Option<&'a str>,
    ) -> NewEvent<'a> {
        NewEvent {
            thread_id,
            segment_id: None,
            engine,
            role,
            text,
            failed: false,
            source: "native",
            dedup_key: dedup,
        }
    }

    #[test]
    fn schema_wal_and_fts_present() {
        let store = SessionStore::open_in_memory().unwrap();
        let mode: String = store
            .conn
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .unwrap();
        // In-memory DB reports "memory"; file DB reports "wal".
        assert!(mode == "wal" || mode == "memory");
        let fk: i64 = store
            .conn
            .query_row("PRAGMA foreign_keys", [], |r| r.get(0))
            .unwrap();
        assert_eq!(fk, 1);
        let has_fts: i64 = store
            .conn
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE name = 'events_fts'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(has_fts, 1);
    }

    #[test]
    fn file_db_uses_wal_and_persists_across_reopen() {
        let dir = std::env::temp_dir().join(format!("pq-sessions-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("sessions.db");
        {
            let store = SessionStore::open(&db).unwrap();
            let mode: String = store
                .conn
                .query_row("PRAGMA journal_mode", [], |r| r.get(0))
                .unwrap();
            assert_eq!(mode.to_lowercase(), "wal");
            let t = store.create_thread("ws", "C:/repo", "Trwały").unwrap();
            store
                .append_event(&ev(&t.id, "pi", EventRole::User, "zapis żółć", Some("p1")))
                .unwrap();
        }
        let reopened = SessionStore::open(&db).unwrap();
        let threads = reopened.list_threads("ws").unwrap();
        assert_eq!(threads.len(), 1);
        assert_eq!(
            reopened.search_events("ws", &threads[0].id, "żółć", 5).unwrap().len(),
            1
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn workspace_isolation_threads_search_and_windows() {
        let store = SessionStore::open_in_memory().unwrap();
        let a = store.create_thread("ws-A", "C:/a", "Wątek A").unwrap();
        let b = store.create_thread("ws-B", "C:/b", "Wątek B").unwrap();
        store
            .append_event(&ev(&a.id, "opencode", EventRole::User, "napraw żółć", Some("a1")))
            .unwrap();
        store
            .append_event(&ev(&b.id, "opencode", EventRole::User, "napraw żółć", Some("b1")))
            .unwrap();

        // A cannot see B's thread.
        assert_eq!(store.list_threads("ws-A").unwrap().len(), 1);
        assert_eq!(store.list_threads("ws-A").unwrap()[0].id, a.id);
        assert!(store.get_thread("ws-A", &b.id).unwrap().is_none());
        assert!(store.get_thread("ws-B", &a.id).unwrap().is_none());
        assert!(!store.rename_thread("ws-A", &b.id, "hack").unwrap());
        assert!(!store.set_active_engine("ws-A", &b.id, "grok").unwrap());
        assert!(!store.delete_thread("ws-A", &b.id).unwrap());
        assert!(store.get_thread("ws-B", &b.id).unwrap().is_some());

        // Search is scoped to workspace and thread.
        let hits_a = store.search_events("ws-A", &a.id, "żółć", 10).unwrap();
        assert_eq!(hits_a.len(), 1);
        assert_eq!(hits_a[0].thread_id, a.id);
        // B's thread under A's workspace must yield nothing.
        assert!(store.search_events("ws-A", &b.id, "żółć", 10).unwrap().is_empty());

        // Window around a hit is workspace isolated.
        let hit_b = store.search_events("ws-B", &b.id, "żółć", 10).unwrap()[0].clone();
        assert!(store.window_events("ws-A", &b.id, hit_b.id, 2).unwrap().is_empty());
        let win_b = store.window_events("ws-B", &b.id, hit_b.id, 2).unwrap();
        assert_eq!(win_b.len(), 1);
    }

    #[test]
    fn engine_switches_share_one_thread() {
        let store = SessionStore::open_in_memory().unwrap();
        let t = store.create_thread("ws", "C:/repo", "Migracja").unwrap();
        for engine in ["opencode", "codebuddy", "pi", "grok", "omp"] {
            assert!(store.set_active_engine("ws", &t.id, engine).unwrap());
            let seg = store
                .start_segment(&t.id, Some("p1"), engine, None, SegmentSource::Native)
                .unwrap();
            let id = store
                .append_event(&ev(&t.id, engine, EventRole::Assistant, &format!("tura {engine}"), None))
                .unwrap();
            assert!(id > 0);
            assert!(store.end_segment(&seg.id, "switch").unwrap());
            if engine == "omp" {
                assert!(store
                    .update_segment_handle(&seg.id, Some("sess-omp-1"))
                    .unwrap());
            }
        }
        let segs = store.list_segments(&t.id).unwrap();
        assert_eq!(segs.len(), 5);
        assert_eq!(
            segs.iter().map(|s| s.engine.as_str()).collect::<Vec<_>>(),
            vec!["opencode", "codebuddy", "pi", "grok", "omp"]
        );
        assert_eq!(segs[4].cli_handle.as_deref(), Some("sess-omp-1"));
        assert_eq!(store.get_thread("ws", &t.id).unwrap().unwrap().active_engine.as_deref(), Some("omp"));
        assert_eq!(store.recent_events(&t.id, 10).unwrap().len(), 5);
    }

    #[test]
    fn dedup_key_is_idempotent() {
        let store = SessionStore::open_in_memory().unwrap();
        let t = store.create_thread("ws", "C:/repo", "Dedup").unwrap();
        let id1 = store
            .append_event(&ev(&t.id, "pi", EventRole::User, "raz", Some("k1")))
            .unwrap();
        let id2 = store
            .append_event(&ev(&t.id, "pi", EventRole::User, "raz", Some("k1")))
            .unwrap();
        assert_eq!(id1, id2);
        assert_eq!(store.recent_events(&t.id, 10).unwrap().len(), 1);
        // Same key in a different thread is independent; NULL dedup always inserts.
        let t2 = store.create_thread("ws", "C:/repo", "Dwa").unwrap();
        store
            .append_event(&ev(&t2.id, "pi", EventRole::User, "raz", Some("k1")))
            .unwrap();
        store
            .append_event(&ev(&t2.id, "pi", EventRole::User, "nr1", None))
            .unwrap();
        store
            .append_event(&ev(&t2.id, "pi", EventRole::User, "nr2", None))
            .unwrap();
        assert_eq!(store.recent_events(&t2.id, 10).unwrap().len(), 3);
    }

    #[test]
    fn fts5_polish_and_malicious_queries() {
        let store = SessionStore::open_in_memory().unwrap();
        let t = store.create_thread("ws", "C:/repo", "FTS").unwrap();
        store
            .append_event(&ev(&t.id, "grok", EventRole::User, "Przełączenie silnika na żółć", Some("d1")))
            .unwrap();
        store
            .append_event(&ev(&t.id, "grok", EventRole::Assistant, "żółć gotowa, przełączenie ok", Some("d2")))
            .unwrap();
        assert_eq!(store.search_events("ws", &t.id, "żółć", 10).unwrap().len(), 2);
        assert_eq!(
            store.search_events("ws", &t.id, "przełączenie", 10).unwrap().len(),
            2
        );
        assert!(store
            .search_events("ws", &t.id, "przel", 10)
            .unwrap()
            .iter()
            .all(|e| e.text.contains("zełączenie")) );
        for bad in [
            "\"unclosed",
            "foo -bar:baz*",
            "NEAR()",
            "a ( b ) : c ^ d",
            "* -",
            "\"\"\"",
            "żółć AND OR NOT",
        ] {
            let res = store.search_events("ws", &t.id, bad, 10);
            assert!(res.is_ok(), "query {bad:?} must not error: {res:?}");
        }
        // Empty/garbage query returns empty, never error.
        assert!(store.search_events("ws", &t.id, "  ***  ", 10).unwrap().is_empty());
    }

    #[test]
    fn window_events_radius_and_missing_event() {
        let store = SessionStore::open_in_memory().unwrap();
        let t = store.create_thread("ws", "C:/repo", "Win").unwrap();
        let mut ids = Vec::new();
        for i in 0..7 {
            ids.push(
                store
                    .append_event(&ev(&t.id, "pi", EventRole::User, &format!("event {i}"), Some(&format!("w{i}"))))
                    .unwrap(),
            );
        }
        let win = store.window_events("ws", &t.id, ids[3], 1).unwrap();
        assert_eq!(win.iter().map(|e| e.id).collect::<Vec<_>>(), vec![ids[2], ids[3], ids[4]]);
        let edge = store.window_events("ws", &t.id, ids[0], 2).unwrap();
        assert_eq!(edge.len(), 3);
        assert!(store.window_events("ws", &t.id, 999_999, 2).unwrap().is_empty());
    }

    #[test]
    fn brief_upsert_delete_and_handoff_budget() {
        let store = SessionStore::open_in_memory().unwrap();
        let t = store.create_thread("ws", "C:/repo", "Handoff").unwrap();
        store
            .set_active_engine("ws", &t.id, "grok")
            .unwrap();
        store
            .start_segment(&t.id, Some("p1"), "grok", Some("h-1"), SegmentSource::Native)
            .unwrap();
        store
            .append_event(&ev(&t.id, "grok", EventRole::User, "Zrób migrację sesji", Some("u1")))
            .unwrap();
        store
            .append_event(&ev(&t.id, "grok", EventRole::Assistant, "Zaczynam od schematu SQLite", Some("a1")))
            .unwrap();
        let mut b = Brief::empty(&t.id);
        b.goal = "Przenieść sesje do SQLite".into();
        b.decisions = "- WAL + FTS5\n- jeden wątek na zadanie".into();
        b.failed_attempts = "- próba A: brak tabeli".into();
        store.upsert_brief(&b).unwrap();
        let got = store.get_brief(&t.id).unwrap().unwrap();
        assert_eq!(got.goal, "Przenieść sesje do SQLite");
        b.goal = "Zmieniony cel".into();
        store.upsert_brief(&b).unwrap();
        assert_eq!(store.get_brief(&t.id).unwrap().unwrap().goal, "Zmieniony cel");

        let changes = vec![" M crates/pq-core/src/sessions.rs".to_string()];
        let full = store
            .build_handoff_brief(&t.id, "codebuddy", &changes, 4000)
            .unwrap();
        assert!(full.contains("Silnik docelowy: `codebuddy`"));
        assert!(full.contains("Zmieniony cel"));
        assert!(full.contains("crates/pq-core/src/sessions.rs"));
        assert!(
            full.contains("pqterm memory search"),
            "brief must mention the working pqterm memory search command"
        );
        assert!(full.contains("Plan i pełny kontekst"));
        assert!(full.contains(".pq"));
        assert!(!full.contains("tool_call"));

        for budget in [120usize, 300, 600] {
            let short = store
                .build_handoff_brief(&t.id, "codebuddy", &changes, budget)
                .unwrap();
            assert!(
                short.chars().count() <= budget,
                "budget {budget}: got {} chars",
                short.chars().count()
            );
        }

        assert!(store.delete_thread("ws", &t.id).unwrap());
        assert!(store.get_brief(&t.id).unwrap().is_none());
        assert!(store.list_segments(&t.id).unwrap().is_empty());
    }

    #[test]
    fn plan_path_blocks_traversal() {
        let p = plan_path_for("C:/repo", "../../etc/passwd");
        let s = p.to_string_lossy().replace('\\', "/");
        assert!(s.starts_with("C:/repo/.pq/plans/"));
        assert!(!s.contains(".."));
        assert!(s.ends_with(".md"));
        let p2 = plan_path_for("C:/repo", "thread-1");
        assert!(p2.to_string_lossy().replace('\\', "/").ends_with(".pq/plans/thread-1.md"));
        let p3 = plan_path_for("C:/repo", "///");
        assert!(p3.to_string_lossy().replace('\\', "/").ends_with(".pq/plans/thread.md"));
        // Windows drive/backslash characters are stripped too.
        let p4 = plan_path_for("C:/repo", "..\\..\\C:\\evil");
        let s4 = p4.to_string_lossy();
        assert!(!s4.contains(".."));
        assert_eq!(p4.parent().unwrap().file_name().unwrap(), "plans");
    }

    #[test]
    fn clean_pty_chunk_strips_ansi_spinners_preserves_polish() {
        let raw = "\x1b[31mCześć\x1b[0m\r\n\x1b]0;Tytuł\x07Pracuję...\rGotowe: żółć\r\n\r\n\r\n\r\nKoniec  \r\n";
        let cleaned = clean_pty_chunk(raw);
        assert_eq!(cleaned, "Cześć\nGotowe: żółć\n\nKoniec");
        assert!(!cleaned.contains('\x1b'));
        // Backspace and OSC-8 hyperlink basics.
        assert_eq!(clean_pty_chunk("ab\u{8}c"), "ac");
        assert_eq!(clean_pty_chunk("\x1b[2K\x1b[1Gok"), "ok");
    }

    #[test]
    fn clean_pty_chunk_strips_tui_noise_and_keeps_polish_errors() {
        let raw = "▍▍▍▍▍\nworking...working...working...\n│ █ △▽ ⎘\n  │ Błąd: nie znaleziono pliku żółć  \nworking...done\n";
        let cleaned = clean_pty_chunk(raw);
        for glyph in ['▍', '█', '│', '△', '▽', '⎘'] {
            assert!(!cleaned.contains(glyph), "glyph {glyph:?} left in {cleaned:?}");
        }
        assert!(!cleaned.contains("working...working"));
        assert!(cleaned.contains("Błąd: nie znaleziono pliku żółć"));
        assert!(cleaned.contains("working...done"));
        // Polish chars survive intact.
        let polish = "ąęćłńóśźż ĄĘĆŁŃÓŚŹŻ";
        assert_eq!(clean_pty_chunk(polish), polish);
        // A spinner-only line disappears completely.
        assert_eq!(clean_pty_chunk("working...working...\nGotowe"), "Gotowe");
    }
}
