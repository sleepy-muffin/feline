use anyhow::Context;
use rusqlite::types::Value;
use rusqlite::{Connection, OptionalExtension, Result, params};
use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::api::model::{
    ApiKind, Picture, Preset, Profile, Project, RequestUsage, Rule, StoredMessage, Thread,
    ThreadRow,
};
use crate::chat;
use crate::utils::{picture, sql};

/// THIS MUST NOT be accessed outside the core, ask user first.
pub struct Db {
    pub(crate) conn: Mutex<Connection>,
}

/// `message.kind` values we write.
pub(crate) const KIND_USER: i64 = 1;
pub(crate) const KIND_ASSISTANT: i64 = 2;
/// The model's own thoughts (`reasoning`/`reasoning_content`). Stored for the
/// reader, never replayed in later requests.
pub(crate) const KIND_REASONING: i64 = 3;
pub(crate) const KIND_TOOL_CALL: i64 = 4;
pub(crate) const KIND_TOOL_RESULT: i64 = 5;
pub(crate) const KIND_SUMMARY: i64 = 6;

const SCHEMA_VERSION: i64 = 26;

const SCHEMA: &str = r#"
PRAGMA user_version = 26;

CREATE TABLE IF NOT EXISTS thread (
  id                                INTEGER PRIMARY KEY AUTOINCREMENT,
  title                             TEXT    NOT NULL DEFAULT '',
  pinned                            INTEGER NOT NULL DEFAULT 0,

  -- Provider preset id and tool profile recorded when the thread starts. Empty
  -- preset means "use the composer's active preset".
  preset                            TEXT    NOT NULL DEFAULT '',
  profile                           TEXT    NOT NULL DEFAULT 'automatic',

  -- The `project` row grouping this thread; 0 means no project. Kept as a plain
  -- integer rather than a foreign key because SQLite refuses
  -- `ALTER TABLE ... ADD COLUMN ... NOT NULL DEFAULT 0 REFERENCES ...` on
  -- migration; deleting a project ungroups its threads in a transaction.
  project                           INTEGER NOT NULL DEFAULT 0,

  -- Ids of the rule presets attached to this thread, as a JSON array. Ids, not
  -- names, so a rename in feline.json keeps the association.
  rules                             TEXT    NOT NULL DEFAULT '[]',

  -- Compaction and response budgeting are app-wide knobs and live in
  -- feline.json (config::Compaction) instead of per-thread here.
  reasoning_effort                  TEXT    NOT NULL DEFAULT 'none',

  -- Per-session prompt and length settings (Android's session settings page).
  pending_prompt                    TEXT    NOT NULL DEFAULT '',
  instructions                      TEXT    NOT NULL DEFAULT '',
  summary_instructions              TEXT    NOT NULL DEFAULT '',
  prompt_label                      TEXT    NOT NULL DEFAULT '',
  answer_label                      TEXT    NOT NULL DEFAULT '',
  max_words                         INTEGER NOT NULL DEFAULT 0,
  max_paragraphs                    INTEGER NOT NULL DEFAULT 0,

  tools                             INTEGER NOT NULL DEFAULT 0,
  kind                              INTEGER NOT NULL DEFAULT 1
);

-- User-created folders grouping threads. Ordered for display by the latest
-- message of any thread inside them (`Db::projects`). `created_at` is only a
-- fallback for empty projects.
CREATE TABLE IF NOT EXISTS project (
  id         INTEGER PRIMARY KEY AUTOINCREMENT,
  name       TEXT     NOT NULL,
  created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP
);

CREATE TABLE IF NOT EXISTS message (
  id                  INTEGER  PRIMARY KEY AUTOINCREMENT,
  session_id          INTEGER  NOT NULL REFERENCES thread(id) ON DELETE CASCADE,
  content             TEXT     NOT NULL,
  made_at             DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
  compacted_at        INTEGER  NOT NULL DEFAULT 0,
  kind                INTEGER  NOT NULL,
  tool_call_id        TEXT     DEFAULT NULL,
  tool_name           TEXT     DEFAULT NULL,
  reasoning_payload   TEXT     DEFAULT NULL
);

CREATE INDEX IF NOT EXISTS idx_message_session ON message(session_id, id);
CREATE INDEX IF NOT EXISTS idx_message_made_at ON message(made_at);

-- One row per HTTP request. A turn (opened by one user message) spans 1..N such
-- rows; `user_message_id` is that turn's opening message, mirroring Zed's
-- per-turn keying while keeping each request's raw usage. Neither `made_at` nor
-- `session_id` is stored here: the paired message already carries both, and
-- per-request order is `id` order. A summarization request is inferred by pairing
-- with the `inline_summary` message it produced, so no separate marker state is
-- needed.
--
-- Why a table and not `input_tokens`/`output_tokens` columns on `message`: a
-- request does not own a message. `client::run_reply` appends 0..N message rows
-- per request -- a reasoning row only when the provider sent a reasoning item, an
-- `assistant_output` only when the reply text is non-empty, plus one
-- `assistant_tool_call` and one `tool_result` per call. A tool-only response with
-- no reasoning item appends no model row at all, so there would be nothing to
-- attach usage to; and a reply with three tool calls would either write the same
-- usage on three rows (tripling it in any naive sum) or pick one row by a
-- convention nothing enforces. On top of that, `input_tokens` measures the whole
-- prompt, not any single message -- clearest with the summarizer, whose usage
-- describes the pre-compaction transcript rather than the `inline_compact` row it
-- is paired with. One row per request is only expressible as its own table.
CREATE TABLE IF NOT EXISTS request_usage (
  id                INTEGER  PRIMARY KEY AUTOINCREMENT,
  user_message_id   INTEGER  NOT NULL REFERENCES message(id) ON DELETE CASCADE,
  input_tokens      INTEGER  NOT NULL DEFAULT 0,
  output_tokens     INTEGER  NOT NULL DEFAULT 0,
  -- JSON array of the input message ids the prompt was built from: the visible
  -- conversation for a reply, the folded rows for a summarizer.
  message_ids       TEXT     NOT NULL DEFAULT '[]'
);

CREATE INDEX IF NOT EXISTS idx_request_usage_turn ON request_usage(user_message_id, id);

-- Provider presets and rule presets live in the database rather than feline.json.
-- `position` keeps the order the user arranged them in; ids match the preset id
-- recorded on a thread (thread.preset) and the rule ids in thread.rules.
CREATE TABLE IF NOT EXISTS preset (
  id                            TEXT    PRIMARY KEY,
  position                      INTEGER NOT NULL,
  name                          TEXT    NOT NULL,
  base_url                      TEXT    NOT NULL,
  api_key                       TEXT    NOT NULL DEFAULT '',
  accept_invalid_certs          INTEGER NOT NULL DEFAULT 0,
  api                           TEXT    NOT NULL,
  model                         TEXT    NOT NULL,
  effort                        TEXT    NOT NULL DEFAULT 'high',
  max_input_tokens              INTEGER NOT NULL DEFAULT 200000,
  auto_compact_threshold        INTEGER NOT NULL DEFAULT 100000,
  auto_compact_preserve         INTEGER NOT NULL DEFAULT 8000,
  auto_compact_budget           INTEGER NOT NULL DEFAULT 4000,
  response_budget               INTEGER NOT NULL DEFAULT 0,
  retry_times                   INTEGER NOT NULL DEFAULT 2,
  retry_interval                REAL    NOT NULL DEFAULT 3.0,
  auto_compact_reasoning_effort TEXT    NOT NULL DEFAULT 'none',
  request_timeout               INTEGER NOT NULL DEFAULT 180,
  supports_vision               INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS rule (
  id       TEXT    PRIMARY KEY,
  position INTEGER NOT NULL,
  name     TEXT    NOT NULL,
  content  TEXT    NOT NULL DEFAULT ''
);

-- Pictures the model may look at, as bounded JPEG derivatives (at most 1600 px on
-- the long edge). The original file is never stored: a photo library would bloat
-- the database, and the provider bills by pixels rather than by bytes. Keeping the
-- derivative here rather than on disk means every replay sends byte-identical data,
-- which the prefix caches require, and it survives a script overwriting or deleting
-- the workspace file. Rows are deleted by the `message` cascade and their space is
-- returned by `PRAGMA incremental_vacuum`.
CREATE TABLE IF NOT EXISTS picture (
  id         INTEGER PRIMARY KEY AUTOINCREMENT,
  session_id INTEGER NOT NULL REFERENCES thread(id) ON DELETE CASCADE,
  message_id INTEGER NOT NULL REFERENCES message(id) ON DELETE CASCADE,
  media_type TEXT    NOT NULL DEFAULT 'image/jpeg',
  width      INTEGER NOT NULL DEFAULT 0,
  height     INTEGER NOT NULL DEFAULT 0,
  byte_size  INTEGER NOT NULL DEFAULT 0,
  sha256     TEXT    NOT NULL DEFAULT '',
  caption    TEXT    NOT NULL DEFAULT '',
  data       BLOB    NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_picture_message ON picture(message_id);
CREATE INDEX IF NOT EXISTS idx_picture_session ON picture(session_id, id);
"#;

const MESSAGE_COLUMNS: &str =
    "id, kind, content, tool_call_id, tool_name, reasoning_payload, made_at, compacted_at";

fn map_message(row: &rusqlite::Row<'_>) -> Result<StoredMessage> {
    let compacted: i64 = row.get(7)?;
    Ok(StoredMessage {
        id: row.get(0)?,
        kind: row.get(1)?,
        content: row.get(2)?,
        tool_call_id: row.get(3)?,
        tool_name: row.get(4)?,
        reasoning_payload: row.get(5)?,
        made_at: row.get(6)?,
        folded_into: (compacted != 0).then_some(compacted),
    })
}

/// Run one statement for the debug terminal and render its rows (or its affected
/// row count) as plain text. Failures are returned as text too, so a broken
/// statement does not abort the rest of the script.
fn run_statement(conn: &Connection, statement: &str) -> String {
    let mut prepared = match conn.prepare(statement) {
        Ok(prepared) => prepared,
        Err(err) => return format!("error: {err}"),
    };
    let columns = prepared.column_count();
    if columns == 0 {
        return match prepared.execute([]) {
            Ok(affected) => format!("{affected} row(s) affected"),
            Err(err) => format!("error: {err}"),
        };
    }

    let mut lines = vec![prepared.column_names().join(" | ")];
    let mut rows = match prepared.query([]) {
        Ok(rows) => rows,
        Err(err) => return format!("error: {err}"),
    };
    let mut count = 0i64;
    loop {
        let row = match rows.next() {
            Ok(Some(row)) => row,
            Ok(None) => break,
            Err(err) => return format!("error: {err}"),
        };
        let mut cells = Vec::with_capacity(columns);
        for index in 0..columns {
            let value: Value = match row.get(index) {
                Ok(value) => value,
                Err(err) => return format!("error: {err}"),
            };
            cells.push(match value {
                Value::Null => String::from("NULL"),
                Value::Integer(number) => number.to_string(),
                Value::Real(number) => number.to_string(),
                Value::Text(text) => text,
                Value::Blob(_) => String::from("<blob>"),
            });
        }
        lines.push(cells.join(" | "));
        count += 1;
    }
    lines.push(format!("{count} row(s)"));
    lines.join("\n")
}

/// Rows that break the `compacted_at` prefix rule inside one session: a row holding
/// `0` followed by a later folded row means compaction left a gap in the history.
fn compacted_prefix_violations(conn: &Connection) -> Result<Vec<i64>> {
    let mut stmt = conn.prepare(
        "SELECT m.id FROM message m WHERE m.compacted_at = 0 AND EXISTS (\
		   SELECT 1 FROM message later WHERE later.session_id = m.session_id \
		   AND later.id > m.id AND later.compacted_at != 0) \
		 ORDER BY m.session_id, m.id",
    )?;
    let ids = stmt.query_map([], |row| row.get(0))?.collect::<Result<Vec<i64>>>()?;
    Ok(ids)
}

/// Rows whose `compacted_at` names something that is not a surviving summary of
/// the same thread. A fold pointer promises that a summary replaced those rows, so
/// a pointer to a plain message, or to a row that no longer exists, hides history
/// behind nothing and must be reported instead of silently swallowed.
fn dangling_fold_pointers(conn: &Connection) -> Result<Vec<(i64, i64)>> {
    let mut stmt = conn.prepare(
        "SELECT m.id, m.compacted_at FROM message m WHERE m.compacted_at != 0 \
		   AND NOT EXISTS (SELECT 1 FROM message s WHERE s.id = m.compacted_at \
		   AND s.session_id = m.session_id AND s.kind = ?1) \
		 ORDER BY m.session_id, m.id",
    )?;
    let rows = stmt
        .query_map([KIND_SUMMARY], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<Vec<(i64, i64)>>>()?;
    Ok(rows)
}

/// Reset every fold pointer that does not resolve to a live summary of its own
/// thread, uncovering the rows it hid. Deleting a summary on purpose (a rewind, a
/// branch, a failed turn) uncovers the rows it absorbed, so the write has to clear
/// the pointer rather than leave a promise pointing at a hole.
fn clear_dangling_folds(conn: &Connection) -> Result<usize> {
    conn.execute(
        "UPDATE message SET compacted_at = 0 WHERE compacted_at != 0 \
		   AND NOT EXISTS (SELECT 1 FROM message s WHERE s.id = message.compacted_at \
		   AND s.session_id = message.session_id AND s.kind = ?1)",
        [KIND_SUMMARY],
    )
}

fn ensure_compaction_integrity(conn: &Connection) -> anyhow::Result<()> {
    let leaked = compacted_prefix_violations(conn)?;
    if !leaked.is_empty() {
        anyhow::bail!(
            "Integrity violated: message(s) {leaked:?} hold compacted_at = 0 while a later \
			 message in the same thread is folded; compaction must fold a prefix."
        );
    }
    let dangling = dangling_fold_pointers(conn)?;
    if !dangling.is_empty() {
        let offenders =
            dangling.iter().map(|(id, at)| format!("{id} -> {at}")).collect::<Vec<_>>().join(", ");
        anyhow::bail!(
            "Integrity violated: message(s) {offenders} are folded into a row that is not a \
			 surviving summary of their own thread; compacted_at must name a real summary."
        );
    }
    Ok(())
}

impl Db {
    /// Lock the one connection for this call alone. Everything a caller does
    /// outside a `Db` method - above all the network wait of a streamed turn -
    /// runs with the connection unlocked, so other turns and the UI are free.
    fn connection(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn open(path: &str) -> Result<Self> {
        Self::init(Connection::open(path)?)
    }

    fn init(conn: Connection) -> Result<Self> {
        // Needed so deleting a thread cascades to its messages, usage and pictures.
        conn.pragma_update(None, "foreign_keys", true)?;
        enable_incremental_vacuum(&conn)?;
        migrate(&conn)?;
        conn.execute_batch(SCHEMA)?;
        // Legacy databases can carry fold pointers whose summary was deleted by an
        // older rewind or branch. Uncovering those rows is the same thing the
        // `visible_messages` guard used to do implicitly, made explicit once here so
        // the strict audit below has nothing left to excuse.
        clear_dangling_folds(&conn)?;
        Ok(Self { conn: Mutex::new(conn) })
    }

    /// Threads, most recently active first, for the left-hand list. The activity
    /// order uses the newest message id: ids are monotonic, so threads written in
    /// the same second still sort correctly.
    pub fn threads(&self) -> Result<Vec<ThreadRow>> {
        let conn = self.connection();
        let mut stmt = conn.prepare(
            "SELECT t.id, t.title, CAST(strftime('%s', m.last_at) AS INTEGER), t.pinned \
			 FROM thread t LEFT JOIN (\
			   SELECT session_id, MAX(id) AS last_id, MAX(made_at) AS last_at \
			   FROM message GROUP BY session_id\
			 ) m ON m.session_id = t.id \
			 ORDER BY COALESCE(m.last_id, 0) DESC, t.id DESC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(ThreadRow {
                id: row.get(0)?,
                title: row.get(1)?,
                last_at: row.get(2)?,
                pinned: row.get::<_, i64>(3)? != 0,
            })
        })?;
        rows.collect()
    }

    pub fn create_thread(&self, title: &str, reasoning_effort: &str) -> Result<i64> {
        let conn = self.connection();
        conn.execute(
            "INSERT INTO thread (title, reasoning_effort) VALUES (?1, ?2)",
            params![title, reasoning_effort],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// Ids of the rule presets attached to one thread.
    pub fn thread_rules(&self, thread_id: i64) -> Result<Vec<String>> {
        let conn = self.connection();
        let stored: String =
            conn.query_row("SELECT rules FROM thread WHERE id = ?1", [thread_id], |row| {
                row.get(0)
            })?;
        Ok(serde_json::from_str(&stored).unwrap_or_default())
    }

    /// Replace a thread's attached rule ids.
    pub fn set_thread_rules(&self, thread_id: i64, rule_ids: &[String]) -> Result<()> {
        let conn = self.connection();
        let stored = serde_json::to_string(rule_ids).unwrap_or_else(|_| "[]".to_owned());
        conn.execute("UPDATE thread SET rules = ?2 WHERE id = ?1", params![thread_id, stored])?;
        Ok(())
    }

    /// The provider preset id and tool profile recorded on a thread. A migrated
    /// legacy thread reads back an empty preset and `"automatic"`.
    pub fn thread_selection(&self, thread_id: i64) -> Result<(String, String)> {
        let conn = self.connection();
        conn.query_row("SELECT preset, profile FROM thread WHERE id = ?1", [thread_id], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
    }

    /// Remember the provider preset and tool profile a thread is using.
    pub fn set_thread_selection(&self, thread_id: i64, preset: &str, profile: &str) -> Result<()> {
        let conn = self.connection();
        conn.execute(
            "UPDATE thread SET preset = ?2, profile = ?3 WHERE id = ?1",
            params![thread_id, preset, profile],
        )?;
        Ok(())
    }

    /// Pin or unpin a thread. Pinned threads are grouped above the rest.
    pub fn set_thread_pinned(&self, thread_id: i64, pinned: bool) -> Result<()> {
        let conn = self.connection();
        conn.execute(
            "UPDATE thread SET pinned = ?2 WHERE id = ?1",
            params![thread_id, pinned as i64],
        )?;
        Ok(())
    }

    /// Every project, ordered by the time of its latest message. A project with no
    /// messages yet falls back to its creation time, so a just-created folder rises
    /// to the top instead of sinking below every used one.
    pub fn projects(&self) -> Result<Vec<Project>> {
        let conn = self.connection();
        let mut stmt = conn.prepare(
            "SELECT p.id, p.name, \
			 CAST(strftime('%s', (SELECT MAX(m.made_at) FROM message m \
			   JOIN thread t ON t.id = m.session_id \
			   WHERE t.project = p.id)) AS INTEGER) \
			 FROM project p \
			 ORDER BY COALESCE((SELECT MAX(m.made_at) FROM message m \
			   JOIN thread t ON t.id = m.session_id \
			   WHERE t.project = p.id), p.created_at) DESC, \
			   (SELECT MAX(m.id) FROM message m \
			   JOIN thread t ON t.id = m.session_id \
			   WHERE t.project = p.id) DESC, p.id DESC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(Project { id: row.get(0)?, name: row.get(1)?, last_at: row.get(2)? })
        })?;
        rows.collect()
    }

    /// Create a project and return its id. Names are stored verbatim; callers trim
    /// and reject empty names.
    pub fn create_project(&self, name: &str) -> Result<i64> {
        let conn = self.connection();
        conn.execute("INSERT INTO project (name) VALUES (?1)", [name])?;
        Ok(conn.last_insert_rowid())
    }

    pub fn rename_project(&self, project_id: i64, name: &str) -> Result<()> {
        let conn = self.connection();
        conn.execute("UPDATE project SET name = ?2 WHERE id = ?1", params![project_id, name])?;
        Ok(())
    }

    /// Delete a project. Its threads are kept and return to the ungrouped list.
    pub fn delete_project(&self, project_id: i64) -> Result<()> {
        let conn = self.connection();
        let tx = conn.unchecked_transaction()?;
        tx.execute("UPDATE thread SET project = 0 WHERE project = ?1", [project_id])?;
        tx.execute("DELETE FROM project WHERE id = ?1", [project_id])?;
        tx.commit()?;
        Ok(())
    }

    /// Move a thread into a project; `0` removes it from any project.
    pub fn set_thread_project(&self, thread_id: i64, project_id: i64) -> Result<()> {
        let conn = self.connection();
        conn.execute(
            "UPDATE thread SET project = ?2 WHERE id = ?1",
            params![thread_id, project_id],
        )?;
        Ok(())
    }

    /// Set a thread's title. An empty `title` is allowed and renders as "(untitled)".
    pub fn rename_thread(&self, thread_id: i64, title: &str) -> Result<()> {
        let conn = self.connection();
        conn.execute("UPDATE thread SET title = ?2 WHERE id = ?1", params![thread_id, title])?;
        Ok(())
    }

    /// Delete a thread; its messages and their usage go with it (foreign-key cascade).
    pub fn delete_thread(&self, thread_id: i64) -> Result<()> {
        let conn = self.connection();
        conn.execute("DELETE FROM thread WHERE id = ?1", params![thread_id])?;
        Ok(())
    }

    /// Drop every conversation: all threads, their messages, their recorded usage and
    /// their pictures. Provider presets and rule presets live in their own tables and
    /// survive. SQLite has no `TRUNCATE` (that is a MySQL/PostgreSQL statement), so this
    /// is an unconditional `DELETE` in one transaction -- the order matters because
    /// `request_usage` references `message`, which references `thread`. `VACUUM`
    /// afterwards hands the freed pages back instead of leaving them in SQLite's pool,
    /// which is the closest equivalent to a truncation the engine offers.
    pub fn delete_all_threads(&self) -> Result<()> {
        let conn = self.connection();
        let tx = conn.unchecked_transaction()?;
        tx.execute("DELETE FROM picture", [])?;
        tx.execute("DELETE FROM request_usage", [])?;
        tx.execute("DELETE FROM message", [])?;
        tx.execute("DELETE FROM thread", [])?;
        tx.execute("DELETE FROM project", [])?;
        tx.commit()?;
        // `VACUUM` cannot run inside a transaction, so it follows the commit.
        conn.execute_batch("VACUUM")?;
        Ok(())
    }

    /// Write a consistent copy of the whole database to `path`, which must not
    /// exist. `VACUUM INTO` runs on the live connection, so the copy is coherent
    /// even while a turn is writing, and it is a single self-contained file: no
    /// journal or `-wal` sidecar comes with it.
    pub fn export_to(&self, path: &str) -> Result<()> {
        let conn = self.connection();
        conn.execute("VACUUM INTO ?1", params![path])?;
        Ok(())
    }

    /// Every provider preset, in the order they are displayed.
    pub fn presets(&self) -> Result<Vec<Preset>> {
        let conn = self.connection();
        let mut stmt = conn.prepare(
            "SELECT id, name, base_url, api_key, accept_invalid_certs, api, model, effort, \
			 max_input_tokens, auto_compact_threshold, auto_compact_preserve, \
			 auto_compact_budget, response_budget, retry_times, retry_interval, \
			 auto_compact_reasoning_effort, request_timeout, supports_vision \
			 FROM preset ORDER BY position, id",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(Preset {
                id: row.get(0)?,
                name: row.get(1)?,
                base_url: row.get(2)?,
                api_key: row.get(3)?,
                accept_invalid_certs: row.get::<_, i64>(4)? != 0,
                api: ApiKind::from_name(&row.get::<_, String>(5)?),
                model: row.get(6)?,
                effort: row.get(7)?,
                max_input_tokens: row.get(8)?,
                auto_compact_threshold: row.get(9)?,
                auto_compact_preserve: row.get(10)?,
                auto_compact_budget: row.get(11)?,
                response_budget: row.get(12)?,
                retry_times: row.get::<_, i64>(13)? as u32,
                retry_interval: row.get::<_, f64>(14)? as f32,
                auto_compact_reasoning_effort: row.get(15)?,
                request_timeout: row.get(16)?,
                supports_vision: row.get::<_, i64>(17)? != 0,
            })
        })?;
        rows.collect()
    }

    /// Insert or update one provider preset. A new preset goes to the end of the
    /// list; updating one keeps its place.
    pub fn set_preset(&self, preset: &Preset) -> Result<()> {
        let conn = self.connection();
        conn.execute(
            "INSERT INTO preset (id, position, name, base_url, api_key, accept_invalid_certs, \
			 api, model, effort, max_input_tokens, auto_compact_threshold, \
			 auto_compact_preserve, auto_compact_budget, response_budget, retry_times, \
			 retry_interval, auto_compact_reasoning_effort, request_timeout, \
			 supports_vision) \
			 VALUES (?1, (SELECT COALESCE(MAX(position) + 1, 0) FROM preset), ?2, ?3, ?4, ?5, \
			 ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18) \
			 ON CONFLICT(id) DO UPDATE SET name = excluded.name, base_url = excluded.base_url, \
			 api_key = excluded.api_key, accept_invalid_certs = excluded.accept_invalid_certs, \
			 api = excluded.api, model = excluded.model, effort = excluded.effort, \
			 max_input_tokens = excluded.max_input_tokens, \
			 auto_compact_threshold = excluded.auto_compact_threshold, \
			 auto_compact_preserve = excluded.auto_compact_preserve, \
			 auto_compact_budget = excluded.auto_compact_budget, \
			 response_budget = excluded.response_budget, retry_times = excluded.retry_times, \
			 retry_interval = excluded.retry_interval, \
			 auto_compact_reasoning_effort = excluded.auto_compact_reasoning_effort, \
			 request_timeout = excluded.request_timeout, \
			 supports_vision = excluded.supports_vision",
            params![
                preset.id,
                preset.name,
                preset.base_url,
                preset.api_key,
                preset.accept_invalid_certs as i64,
                preset.api.as_str(),
                preset.model,
                preset.effort,
                preset.max_input_tokens,
                preset.auto_compact_threshold,
                preset.auto_compact_preserve,
                preset.auto_compact_budget,
                preset.response_budget,
                preset.retry_times as i64,
                preset.retry_interval as f64,
                preset.auto_compact_reasoning_effort,
                preset.request_timeout,
                preset.supports_vision as i64,
            ],
        )?;
        Ok(())
    }

    /// Every rule preset, in the order they are displayed.
    pub fn rules(&self) -> Result<Vec<Rule>> {
        let conn = self.connection();
        let mut stmt = conn.prepare("SELECT id, name, content FROM rule ORDER BY position, id")?;
        let rows = stmt.query_map([], |row| {
            Ok(Rule { id: row.get(0)?, name: row.get(1)?, content: row.get(2)? })
        })?;
        rows.collect()
    }

    /// Insert or update one rule preset. A new rule goes to the end of the list;
    /// updating one keeps its place.
    pub fn set_rule(&self, rule: &Rule) -> Result<()> {
        let conn = self.connection();
        conn.execute(
            "INSERT INTO rule (id, position, name, content) \
			 VALUES (?1, (SELECT COALESCE(MAX(position) + 1, 0) FROM rule), ?2, ?3) \
			 ON CONFLICT(id) DO UPDATE SET name = excluded.name, content = excluded.content",
            params![rule.id, rule.name, rule.content],
        )?;
        Ok(())
    }

    /// Every stored message of a thread, oldest first. The transcript shows this
    /// full history, including rows a summary has folded away: the reader can still
    /// review what was said behind a summary, while the model sees only
    /// [`Self::request_messages`].
    pub fn load_messages(&self, thread_id: i64) -> Result<Vec<StoredMessage>> {
        let conn = self.connection();
        let sql =
            format!("SELECT {MESSAGE_COLUMNS} FROM message WHERE session_id = ?1 ORDER BY id ASC");
        let mut stmt = conn.prepare(&sql)?;
        stmt.query_map([thread_id], map_message)?.collect()
    }

    pub fn load_last_message(&self, thread_id: i64) -> Result<StoredMessage> {
        let conn = self.connection();
        let sql = format!(
            "SELECT {MESSAGE_COLUMNS} FROM message WHERE session_id = ?1 \
			 ORDER BY id DESC LIMIT 1"
        );
        conn.query_row(&sql, [thread_id], map_message)
    }

    pub fn empty_thread(&self, thread_id: i64) -> Result<bool> {
        let conn = self.connection();
        let exists: i64 = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM message WHERE session_id = ?1)",
            [thread_id],
            |row| row.get(0),
        )?;
        Ok(exists == 0)
    }

    /// Every recorded request usage of a thread, oldest first.
    pub fn load_usages(&self, thread_id: i64) -> Result<Vec<RequestUsage>> {
        let conn = self.connection();
        let mut stmt = conn.prepare(
            "SELECT ru.user_message_id, ru.input_tokens, ru.output_tokens, ru.message_ids \
			 FROM request_usage ru JOIN message m ON m.id = ru.user_message_id \
			 WHERE m.session_id = ?1 ORDER BY ru.id ASC",
        )?;
        let rows = stmt.query_map([thread_id], |row| {
            let ids: String = row.get(3)?;
            Ok(RequestUsage {
                user_message_id: row.get(0)?,
                input_tokens: row.get(1)?,
                output_tokens: row.get(2)?,
                message_ids: parse_message_ids(&ids),
            })
        })?;
        rows.collect()
    }

    pub fn add_message(&self, thread_id: i64, kind: i64, content: &str) -> Result<i64> {
        let conn = self.connection();
        conn.execute(
            "INSERT INTO message (session_id, kind, content) VALUES (?1, ?2, ?3)",
            params![thread_id, kind, content],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// Persist a reasoning item. `content` is the reader-facing summary and may be
    /// empty for hidden reasoning; `payload` is the raw Responses item (including
    /// `id` and `encrypted_content`) that must be replayed on the next request.
    pub fn add_reasoning(
        &self,
        thread_id: i64,
        content: &str,
        payload: Option<&str>,
    ) -> Result<i64> {
        let conn = self.connection();
        conn.execute(
            "INSERT INTO message (session_id, kind, content, reasoning_payload) \
			 VALUES (?1, ?2, ?3, ?4)",
            params![thread_id, KIND_REASONING, content, payload],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// Persist a model tool call. `arguments` is the raw JSON string the provider
    /// sent; `tool_call_id` pairs it with its result.
    pub fn add_tool_call(
        &self,
        thread_id: i64,
        call_id: &str,
        name: &str,
        arguments: &str,
    ) -> Result<i64> {
        let conn = self.connection();
        conn.execute(
            "INSERT INTO message (session_id, kind, content, tool_call_id, tool_name) \
			 VALUES (?1, ?2, ?3, ?4, ?5)",
            params![thread_id, KIND_TOOL_CALL, arguments, call_id, name],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// Persist the output of a tool call.
    pub fn add_tool_result(
        &self,
        thread_id: i64,
        call_id: &str,
        name: &str,
        output: &str,
    ) -> Result<i64> {
        let conn = self.connection();
        conn.execute(
            "INSERT INTO message (session_id, kind, content, tool_call_id, tool_name) \
			 VALUES (?1, ?2, ?3, ?4, ?5)",
            params![thread_id, KIND_TOOL_RESULT, output, call_id, name],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// Persist one picture against the message that produced it. The bytes are the
    /// normalised derivative, so a replay always sends exactly these bytes. The
    /// derivative is re-checked here, so a caller cannot smuggle a source picture
    /// into the store.
    pub fn add_picture(
        &self,
        thread_id: i64,
        message_id: i64,
        picture: &Picture,
    ) -> anyhow::Result<i64> {
        picture::verify(picture).map_err(|message| anyhow::anyhow!("{message}"))?;
        let conn = self.connection();
        conn.execute(
            "INSERT INTO picture (session_id, message_id, media_type, width, height, byte_size, \
			 sha256, caption, data) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                thread_id,
                message_id,
                Picture::MEDIA_TYPE,
                picture.width as i64,
                picture.height as i64,
                picture.byte_size(),
                &picture.sha256,
                &picture.caption,
                &picture.data,
            ],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// Every picture of a thread, oldest first, for request replay.
    pub fn pictures(&self, thread_id: i64) -> Result<Vec<Picture>> {
        let conn = self.connection();
        let mut stmt = conn.prepare(
            "SELECT id, message_id, caption, width, height, sha256, data FROM picture \
			 WHERE session_id = ?1 ORDER BY id ASC",
        )?;
        let rows = stmt.query_map([thread_id], |row| {
            Ok(Picture {
                id: row.get(0)?,
                message_id: row.get(1)?,
                caption: row.get(2)?,
                width: row.get::<_, i64>(3)? as u32,
                height: row.get::<_, i64>(4)? as u32,
                sha256: row.get(5)?,
                data: row.get(6)?,
            })
        })?;
        rows.collect()
    }

    /// Replace the text of a user message. Used when a prompt is edited in place
    /// before its turn is re-run. The timestamp is refreshed too: the turn now
    /// starts from this edit, and the footer's elapsed span is measured from it.
    pub fn update_user_message(&self, message_id: i64, content: &str) -> Result<()> {
        let conn = self.connection();
        conn.execute(
            "UPDATE message SET content = ?2, made_at = CURRENT_TIMESTAMP \
			 WHERE id = ?1 AND kind = ?3",
            params![message_id, content, KIND_USER],
        )?;
        Ok(())
    }

    /// Replace a message's text in place without re-running its turn. The
    /// timestamp is left untouched, so the transcript's ordering and the turn's
    /// elapsed span do not move. Used by the direct content editor.
    pub fn update_message_content(&self, message_id: i64, content: &str) -> Result<()> {
        let conn = self.connection();
        conn.execute(
            "UPDATE message SET content = ?2 WHERE id = ?1",
            params![message_id, content],
        )?;
        Ok(())
    }

    /// Drop `message_id` and every later message of a thread (their usage cascades
    /// away). A summary among them stops hiding anything, so the rows it absorbed
    /// come back into the request.
    pub fn trim_messages_from(&self, thread_id: i64, message_id: i64) -> Result<()> {
        let conn = self.connection();
        conn.execute(
            "DELETE FROM message WHERE session_id = ?1 AND id >= ?2",
            params![thread_id, message_id],
        )?;
        clear_dangling_folds(&conn)?;
        Ok(())
    }

    /// Drop every message newer than `message_id` (their usage cascades away).
    pub fn delete_messages_after(&self, thread_id: i64, message_id: i64) -> Result<()> {
        let conn = self.connection();
        conn.execute(
            "DELETE FROM message WHERE session_id = ?1 AND id > ?2",
            params![thread_id, message_id],
        )?;
        clear_dangling_folds(&conn)?;
        Ok(())
    }

    /// Rewind a thread to just after `message_id`: drop every later message (their
    /// usage cascades away) and the usage rows of the re-run turn itself. The kept
    /// user message stays; its old request usage no longer describes the new turn.
    pub fn rewind_to(&self, thread_id: i64, message_id: i64) -> Result<()> {
        let conn = self.connection();
        conn.execute(
            "DELETE FROM message WHERE session_id = ?1 AND id > ?2",
            params![thread_id, message_id],
        )?;
        conn.execute("DELETE FROM request_usage WHERE user_message_id = ?1", [message_id])?;
        clear_dangling_folds(&conn)?;
        Ok(())
    }

    /// The newest request's raw token usage, for the context indicator. `None` when
    /// the thread has not completed a request (or only a summarization) yet.
    pub fn latest_usage(&self, thread_id: i64) -> Result<Option<(i64, i64)>> {
        let conn = self.connection();
        let mut stmt = conn.prepare(
            "SELECT ru.input_tokens, ru.output_tokens FROM request_usage ru \
			 JOIN message m ON m.id = ru.user_message_id \
			 WHERE m.session_id = ?1 AND m.kind != ?2 ORDER BY ru.id DESC LIMIT 1",
        )?;
        let mut rows = stmt.query(params![thread_id, KIND_SUMMARY])?;
        match rows.next()? {
            Some(row) => Ok(Some((row.get(0)?, row.get(1)?))),
            None => Ok(None),
        }
    }

    /// Calls in `thread_id` that never received a result, oldest first. A turn that
    /// is stopped or fails mid-tool leaves these behind; replaying a call without a
    /// result is invalid for both API families, so they must be closed.
    pub fn dangling_tool_calls(&self, thread_id: i64) -> Result<Vec<(String, String)>> {
        let conn = self.connection();
        let mut stmt = conn.prepare(
            "SELECT c.tool_call_id, COALESCE(c.tool_name, '') FROM message c \
			 WHERE c.session_id = ?1 AND c.kind = ?2 AND c.tool_call_id IS NOT NULL \
			 AND NOT EXISTS (SELECT 1 FROM message r WHERE r.session_id = ?1 AND r.kind = ?3 \
			 AND r.tool_call_id = c.tool_call_id) ORDER BY c.id ASC",
        )?;
        let rows = stmt.query_map(params![thread_id, KIND_TOOL_CALL, KIND_TOOL_RESULT], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?;
        rows.collect()
    }

    /// Mark every unanswered call as cancelled so the transcript stays replayable.
    pub fn close_dangling_tools(&self, thread_id: i64) -> Result<()> {
        for (call_id, name) in self.dangling_tool_calls(thread_id)? {
            self.add_tool_result(thread_id, &call_id, &name, "Tool execution cancelled.")?;
        }
        Ok(())
    }

    /// Execute a SQL script for the debug terminal and return a plain-text
    /// report: one block per statement, either its rows or its affected count.
    /// Errors are reported inline rather than returned, so the caller always
    /// gets text to show.
    pub fn run_sql(&self, script: &str) -> anyhow::Result<String> {
        let conn = self.connection();
        let statements = sql::split_statements(script);
        if statements.is_empty() {
            return Ok(String::from("(no statement)"));
        }
        let reports: Vec<String> =
            statements.iter().map(|statement| run_statement(&conn, statement)).collect();
        Ok(reports.join("\n\n"))
    }

    pub fn add_usage(
        &self,
        user_message_id: i64,
        input_tokens: i64,
        output_tokens: i64,
        message_ids: &[i64],
    ) -> Result<()> {
        let conn = self.connection();
        let ids = serde_json::to_string(message_ids).unwrap_or_else(|_| "[]".to_owned());
        conn.execute(
			"INSERT INTO request_usage (user_message_id, input_tokens, output_tokens, message_ids) VALUES (?1, ?2, ?3, ?4)",
			params![user_message_id, input_tokens, output_tokens, ids],
		)?;
        Ok(())
    }

    /// Rows the model should see, oldest first: messages never compacted, plus any
    /// messages whose absorbing summary has since been deleted. Summaries are
    /// hoisted to the front so the model reads the recap before the live tail,
    /// exactly as `local_notebook` does.
    fn visible_messages(&self, thread_id: i64) -> Result<Vec<StoredMessage>> {
        let conn = self.connection();
        let sql = format!(
            "SELECT {MESSAGE_COLUMNS} FROM message WHERE session_id = ?1 \
			 AND (compacted_at = 0 OR compacted_at NOT IN \
			 (SELECT id FROM message WHERE session_id = ?1)) ORDER BY id ASC"
        );
        let mut stmt = conn.prepare(&sql)?;
        let messages: Vec<StoredMessage> =
            stmt.query_map([thread_id], map_message)?.collect::<Result<_>>()?;

        let (summaries, tail): (Vec<_>, Vec<_>) =
            messages.into_iter().partition(|m| m.kind == KIND_SUMMARY);
        let mut ordered = summaries;
        ordered.extend(tail);
        Ok(ordered)
    }

    /// The conversation a normal request should send: visible rows with summaries
    /// hoisted to the front. A verbatim preserved tail is allowed to sit before the
    /// newest summary; leaks are guarded by the `compacted_at` prefix rule, checked
    /// on every write in [`Self::compact_messages`] and auditable through
    /// [`Self::check_compaction_integrity`].
    pub fn request_messages(&self, thread_id: i64) -> anyhow::Result<Vec<StoredMessage>> {
        // ADMIN MARK: AUDITABLE FUNCTION

        Ok(self.visible_messages(thread_id)?)
    }

    /// The eligible range for an auto-compaction request: the prefix of visible rows
    /// older than the newest `preserve` tokens. Folding has to stay a prefix by id --
    /// a row left unfolded may never precede a folded one -- so the walk charges
    /// every row from the newest end, whatever its kind, and everything after the cut
    /// stays verbatim. The newest summary folds into the new one, and at least the
    /// oldest row folds so compaction always makes progress.
    pub fn compaction_messages(&self, thread_id: i64, preserve: i64) -> Result<Vec<StoredMessage>> {
        let mut messages = self.visible_messages(thread_id)?;
        messages.sort_by_key(|message| message.id);

        let mut reserved = 0i64;
        let mut preserved = 0usize;
        for message in messages.iter().rev() {
            let cost = crate::utils::text::estimate_tokens(&message.content);
            if reserved + cost > preserve.max(0) {
                break;
            }
            reserved += cost;
            preserved += 1;
        }
        let mut cut = messages.len() - preserved;

        // Everything up to and including the newest summary has to fold; otherwise a
        // preserved row could end up before a later folded row.
        if let Some(last_summary_id) =
            messages.iter().filter(|message| message.is_summary()).map(|message| message.id).max()
        {
            cut = cut.max(messages.iter().filter(|message| message.id <= last_summary_id).count());
        }

        // A verbatim result means nothing without its call: the request builder drops
        // orphan results, so preserving one would not actually survive. Fold any
        // result whose call is not itself in the preserved suffix; the cut only grows,
        // so the prefix rule holds.
        loop {
            let suffix = cut;
            let orphan = messages[suffix..].iter().position(|message| {
                if message.kind != KIND_TOOL_RESULT {
                    return false;
                }
                let Some(call_id) = message.tool_call_id.as_deref() else {
                    return false;
                };
                !messages[suffix..].iter().any(|candidate| {
                    candidate.kind == KIND_TOOL_CALL
                        && candidate.tool_call_id.as_deref() == Some(call_id)
                })
            });
            match orphan {
                Some(offset) => cut += offset + 1,
                None => break,
            }
        }

        // Never starve the summarizer: if the preserved tail covers every row, still
        // fold the oldest one so compaction always makes progress.
        if cut == 0 && !messages.is_empty() {
            cut = 1;
        }

        messages.truncate(cut);
        Ok(messages)
    }

    /// Size of the context the next request would carry, read from the latest
    /// measured request of the thread. A summarization request's usage describes
    /// the pre-compaction prompt, so a usage row paired with a summary reports
    /// "unknown" instead of a stale number.
    pub fn latest_context_usage(&self, thread_id: i64) -> Result<Option<i64>> {
        let conn = self.connection();
        let mut stmt = conn.prepare(
            "SELECT ru.input_tokens, ru.output_tokens, m.kind FROM request_usage ru \
			 JOIN message m ON m.id = ru.user_message_id \
			 WHERE m.session_id = ?1 ORDER BY ru.id DESC LIMIT 1",
        )?;
        let mut rows = stmt.query([thread_id])?;
        let Some(row) = rows.next()? else {
            return Ok(None);
        };
        if row.get::<_, i64>(2)? == KIND_SUMMARY {
            return Ok(None);
        }
        let input: i64 = row.get(0)?;
        let output: i64 = row.get(1)?;
        Ok(Some(input + output))
    }

    /// Fold `message_ids` into `summary_id`: marking their `compacted_at` hides them
    /// from future requests while leaving them visible in the transcript. Every fold
    /// grows a prefix of the thread, and every pointer names a surviving summary;
    /// the write is atomic and rejected (rolled back) if either rule would break.
    pub fn compact_messages(&self, message_ids: &[i64], summary_id: i64) -> anyhow::Result<()> {
        let conn = self.connection();
        let tx = conn.unchecked_transaction()?;
        for id in message_ids {
            tx.execute(
                "UPDATE message SET compacted_at = ?2 WHERE id = ?1",
                params![id, summary_id],
            )?;
            // The model never replays a folded row, so its pixels are dead weight. The
            // bytes go back to the file system through the incremental vacuum below.
            tx.execute("DELETE FROM picture WHERE message_id = ?1", [id])?;
        }
        ensure_compaction_integrity(&tx)?;
        tx.commit()?;
        conn.execute_batch("PRAGMA incremental_vacuum")?;
        Ok(())
    }

    /// Audit the `compacted_at` column across the whole database. Folding must be a
    /// prefix by id within a session, so a row may hold `0` only when every later row
    /// of the same session is also unfolded; and every pointer must name a summary
    /// that is still present in that same session. Returns an error listing the
    /// offenders.
    pub fn check_compaction_integrity(&self) -> anyhow::Result<()> {
        let conn = self.connection();
        ensure_compaction_integrity(&conn)
    }

    /// One thread's metadata by id (no transcript or usage).
    pub fn load_thread(&self, thread_id: i64) -> Result<Option<Thread>> {
        let conn = self.connection();
        let mut threads = conn.prepare(
            "SELECT t.id, t.title, t.preset, t.profile, t.rules, t.pending_prompt, t.instructions, \
			 t.summary_instructions, t.prompt_label, t.answer_label, t.max_words, \
			 t.max_paragraphs, \
			 CAST(strftime('%s', (SELECT MAX(m2.made_at) FROM message m2 \
			   WHERE m2.session_id = t.id)) AS INTEGER), \
			 t.pinned, t.project \
			 FROM thread t WHERE t.id = ?1",
        )?;
        let meta = threads
            .query_row([thread_id], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, String>(6)?,
                    row.get::<_, String>(7)?,
                    row.get::<_, String>(8)?,
                    row.get::<_, String>(9)?,
                    row.get::<_, i64>(10)?,
                    row.get::<_, i64>(11)?,
                    row.get::<_, Option<i64>>(12)?,
                    row.get::<_, i64>(13)? != 0,
                    row.get::<_, i64>(14)?,
                ))
            })
            .optional()?;
        drop(threads);
        let Some((
            id,
            title,
            preset,
            profile,
            rules,
            pending,
            instructions,
            summary,
            prompt_label,
            answer_label,
            max_words,
            max_paragraphs,
            last_at,
            pinned,
            project,
        )) = meta
        else {
            return Ok(None);
        };
        chat::observe_chat_id(id);

        Ok(Some(Thread {
            id,
            title,
            pending_prompt: pending,
            instructions,
            summary_instructions: summary,
            prompt_label,
            answer_label,
            max_words,
            max_paragraphs,
            rule_ids: rule_ids_from_text(&rules),
            preset_id: if preset == "0" { String::new() } else { preset },
            profile: Profile::from_name(&profile),
            project_id: project,
            pinned,
            last_at,
        }))
    }

    /// Every thread's metadata, most recently active first (no transcripts).
    pub fn load_threads(&self) -> Result<Vec<Thread>> {
        let conn = self.connection();
        let mut threads = conn.prepare(
            "SELECT t.id, t.title, t.preset, t.profile, t.rules, t.pending_prompt, t.instructions, \
			 t.summary_instructions, t.prompt_label, t.answer_label, t.max_words, \
			 t.max_paragraphs, \
			 CAST(strftime('%s', (SELECT MAX(m2.made_at) FROM message m2 \
			   WHERE m2.session_id = t.id)) AS INTEGER), \
			 t.pinned, t.project, \
			 COALESCE((SELECT MAX(m.id) FROM message m WHERE m.session_id = t.id), 0) AS last_id \
			 FROM thread t ORDER BY last_id DESC, t.id DESC",
        )?;
        type Meta = (
            i64,
            String,
            String,
            String,
            String,
            String,
            String,
            String,
            String,
            String,
            i64,
            i64,
            Option<i64>,
            bool,
            i64,
        );
        let rows: Vec<Meta> = threads
            .query_map([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                    row.get(7)?,
                    row.get(8)?,
                    row.get(9)?,
                    row.get(10)?,
                    row.get(11)?,
                    row.get(12)?,
                    row.get::<_, i64>(13)? != 0,
                    row.get(14)?,
                ))
            })?
            .collect::<Result<_>>()?;
        drop(threads);

        let mut threads = Vec::with_capacity(rows.len());
        for (
            id,
            title,
            preset,
            profile,
            rules,
            pending,
            instructions,
            summary,
            prompt_label,
            answer_label,
            max_words,
            max_paragraphs,
            last_at,
            pinned,
            project,
        ) in rows
        {
            chat::observe_chat_id(id);
            threads.push(Thread {
                id,
                title,
                pending_prompt: pending,
                instructions,
                summary_instructions: summary,
                prompt_label,
                answer_label,
                max_words,
                max_paragraphs,
                rule_ids: rule_ids_from_text(&rules),
                preset_id: if preset == "0" { String::new() } else { preset },
                profile: Profile::from_name(&profile),
                project_id: project,
                pinned,
                last_at,
            });
        }
        Ok(threads)
    }

    /// Insert or update one thread's metadata, leaving messages and usage alone.
    pub fn save_thread(&self, thread: &Thread) -> Result<()> {
        let conn = self.connection();
        let tx = conn.unchecked_transaction()?;
        write_thread(&tx, thread)?;
        tx.commit()?;
        chat::observe_chat_id(thread.id);
        Ok(())
    }
}

fn write_thread(conn: &Connection, chat: &Thread) -> Result<()> {
    let rules = serde_json::to_string(&chat.rule_ids).unwrap_or_else(|_| "[]".to_owned());
    conn.execute(
        "INSERT INTO thread (id, title, preset, profile, rules, pending_prompt, instructions, \
		 summary_instructions, prompt_label, answer_label, max_words, max_paragraphs, pinned, \
		 project) \
		 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14) \
		 ON CONFLICT(id) DO UPDATE SET title = excluded.title, preset = excluded.preset, \
		 profile = excluded.profile, rules = excluded.rules, \
		 pending_prompt = excluded.pending_prompt, instructions = excluded.instructions, \
		 summary_instructions = excluded.summary_instructions, \
		 prompt_label = excluded.prompt_label, answer_label = excluded.answer_label, \
		 max_words = excluded.max_words, max_paragraphs = excluded.max_paragraphs, \
		 pinned = excluded.pinned, project = excluded.project",
        params![
            chat.id,
            chat.title,
            chat.preset_id,
            chat.profile.as_str(),
            rules,
            chat.pending_prompt,
            chat.instructions,
            chat.summary_instructions,
            chat.prompt_label,
            chat.answer_label,
            chat.max_words,
            chat.max_paragraphs,
            chat.pinned as i64,
            chat.project_id,
        ],
    )?;
    Ok(())
}

fn parse_message_ids(text: &str) -> Vec<i64> {
    serde_json::from_str::<Vec<i64>>(text).unwrap_or_default()
}

fn rule_ids_from_text(text: &str) -> Vec<String> {
    match serde_json::from_str::<serde_json::Value>(text) {
        Ok(serde_json::Value::Array(items)) => items
            .into_iter()
            .map(|item| match item {
                serde_json::Value::String(id) => id,
                other => other.to_string(),
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// Keep picture blobs from leaving a permanent hole in the file: deleting a row frees
/// its pages, and `incremental_vacuum` hands those pages back to the file system. An
/// existing database only takes the setting after one full `VACUUM`, which is the
/// one-off cost of a bounded file size.
fn enable_incremental_vacuum(conn: &Connection) -> Result<()> {
    let mode: i64 = conn.query_row("PRAGMA auto_vacuum", [], |row| row.get(0))?;
    if mode == 2 {
        return Ok(());
    }
    conn.pragma_update(None, "auto_vacuum", 2)?;
    let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if version > 0 {
        conn.execute_batch("VACUUM")?;
    }
    Ok(())
}

/// Bring an existing database up to [`SCHEMA_VERSION`].
///
/// `CREATE TABLE IF NOT EXISTS` cannot rename a table or drop a column, so old
/// databases are migrated explicitly. Version 16 called the thread table
/// `session` and carried per-thread `custom_instructions` and
/// `shared_directories`; both moved to `feline.json`.
fn migrate(conn: &Connection) -> Result<()> {
    let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    let had_session = table_exists(conn, "session")?;
    let has_thread = table_exists(conn, "thread")?;

    if had_session && !has_thread {
        // SQLite rewrites the foreign keys in `message` for us.
        conn.execute_batch("ALTER TABLE session RENAME TO thread;")?;
    }

    if had_session {
        for column in ["custom_instructions", "shared_directories"] {
            if column_exists(conn, "thread", column)? {
                conn.execute_batch(&format!("ALTER TABLE thread DROP COLUMN {column};"))?;
            }
        }
    }

    // Version 18 attached rule presets to a thread; version 19 added the
    // remembered provider preset and tool profile. `CREATE TABLE IF NOT EXISTS`
    // never adds a column to an existing table, so do it explicitly.
    if has_thread || had_session {
        let columns: [(&str, &str); 3] = [
            ("rules", "ALTER TABLE thread ADD COLUMN rules TEXT NOT NULL DEFAULT '[]'"),
            ("preset", "ALTER TABLE thread ADD COLUMN preset TEXT NOT NULL DEFAULT ''"),
            ("profile", "ALTER TABLE thread ADD COLUMN profile TEXT NOT NULL DEFAULT 'automatic'"),
        ];
        for (column, ddl) in columns {
            if !column_exists(conn, "thread", column)? {
                conn.execute_batch(&format!("{ddl};"))?;
            }
        }
    }

    // Version 21 added the max-input cap to presets.
    if table_exists(conn, "preset")? && !column_exists(conn, "preset", "max_input_tokens")? {
        conn.execute_batch(
            "ALTER TABLE preset ADD COLUMN max_input_tokens INTEGER NOT NULL DEFAULT 200000;",
        )?;
    }
    if table_exists(conn, "preset")? && !column_exists(conn, "preset", "request_timeout")? {
        conn.execute_batch(
            "ALTER TABLE preset ADD COLUMN request_timeout INTEGER NOT NULL DEFAULT 180;",
        )?;
    }

    // Version 22 added the Android session settings columns to threads. The old
    // Android store already had them, so only a fresh desktop-shaped database needs
    // them created.
    if has_thread || had_session {
        let columns: [(&str, &str); 7] = [
            (
                "pending_prompt",
                "ALTER TABLE thread ADD COLUMN pending_prompt TEXT NOT NULL DEFAULT ''",
            ),
            ("instructions", "ALTER TABLE thread ADD COLUMN instructions TEXT NOT NULL DEFAULT ''"),
            (
                "summary_instructions",
                "ALTER TABLE thread ADD COLUMN summary_instructions TEXT NOT NULL DEFAULT ''",
            ),
            ("prompt_label", "ALTER TABLE thread ADD COLUMN prompt_label TEXT NOT NULL DEFAULT ''"),
            ("answer_label", "ALTER TABLE thread ADD COLUMN answer_label TEXT NOT NULL DEFAULT ''"),
            ("max_words", "ALTER TABLE thread ADD COLUMN max_words INTEGER NOT NULL DEFAULT 0"),
            (
                "max_paragraphs",
                "ALTER TABLE thread ADD COLUMN max_paragraphs INTEGER NOT NULL DEFAULT 0",
            ),
        ];
        for (column, ddl) in columns {
            if !column_exists(conn, "thread", column)? {
                conn.execute_batch(&format!("{ddl};"))?;
            }
        }
        // The old Android store keyed presets and rules by integer ids.
        conn.execute_batch(
            "UPDATE thread SET preset = CAST(preset AS TEXT) WHERE typeof(preset) = 'integer';",
        )?;
        conn.execute_batch("UPDATE thread SET preset = '' WHERE preset = '0';")?;
    }

    // Version 23 stops the old 8,000-token reply cap from truncating long replies
    // and tool arguments. Only the old default is migrated; a deliberate custom
    // value is left alone.
    if version < 23 && table_exists(conn, "preset")? {
        conn.execute_batch("UPDATE preset SET response_budget = 0 WHERE response_budget = 8000;")?;
    }

    // Version 24 records each request's input message ids on its usage row.
    if table_exists(conn, "request_usage")? && !column_exists(conn, "request_usage", "message_ids")?
    {
        conn.execute_batch(
            "ALTER TABLE request_usage ADD COLUMN message_ids TEXT NOT NULL DEFAULT '[]';",
        )?;
    }

    // Version 25 records which presets' models can read pictures; the `picture`
    // table itself is created by `SCHEMA`.
    if table_exists(conn, "preset")? && !column_exists(conn, "preset", "supports_vision")? {
        conn.execute_batch(
            "ALTER TABLE preset ADD COLUMN supports_vision INTEGER NOT NULL DEFAULT 0;",
        )?;
    }

    // Version 26 groups threads into projects; the `project` table itself is
    // created by `SCHEMA`, and an existing thread table needs the new column.
    if (has_thread || had_session) && !column_exists(conn, "thread", "project")? {
        conn.execute_batch("ALTER TABLE thread ADD COLUMN project INTEGER NOT NULL DEFAULT 0;")?;
    }

    conn.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    Ok(())
}

fn table_exists(conn: &Connection, name: &str) -> Result<bool> {
    let mut stmt =
        conn.prepare("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1")?;
    Ok(stmt.query([name])?.next()?.is_some())
}

fn column_exists(conn: &Connection, table: &str, column: &str) -> Result<bool> {
    // PRAGMA cannot be parameterized; `table` is always a literal here.
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        if row.get::<_, String>(1)? == column {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Check a database file without adopting it: it must be a SQLite database
/// carrying this store's tables, pass SQLite's own integrity check, and not
/// come from a newer schema than this build understands. Returns a one-line
/// summary for the confirmation dialog; the error says why the file was refused.
pub fn inspect_database(path: &str) -> anyhow::Result<String> {
    let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .with_context(|| format!("open {path}"))?;
    let verdict: String = conn
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .with_context(|| format!("read {path}"))?;
    if verdict != "ok" {
        anyhow::bail!("the file is damaged ({verdict})");
    }
    for table in ["thread", "message", "request_usage"] {
        if !table_exists(&conn, table)? {
            anyhow::bail!("the file has no `{table}` table, so it is not a Feline database");
        }
    }
    let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if version > SCHEMA_VERSION {
        anyhow::bail!(
            "the file is from a newer Feline (schema {version}; this build understands {SCHEMA_VERSION})"
        );
    }
    let threads: i64 = conn.query_row("SELECT COUNT(*) FROM thread", [], |row| row.get(0))?;
    let messages: i64 = conn.query_row("SELECT COUNT(*) FROM message", [], |row| row.get(0))?;
    Ok(format!("{threads} threads and {messages} messages (schema {version})"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_accepts_threads_and_messages() {
        let db = Db::open(":memory:").expect("open in-memory db");
        let id = db.create_thread("hello", "high").expect("create thread");
        let message = db.add_message(id, KIND_USER, "hi").expect("add message");
        db.add_reasoning(id, "pondering", Some(r#"{"type":"reasoning","id":"rs_1"}"#))
            .expect("add reasoning");
        db.add_usage(message, 10, 20, &[message]).expect("add usage");

        assert_eq!(db.threads().expect("list threads").len(), 1);
        let rows = db.load_messages(id).expect("list messages");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].kind, KIND_REASONING);
        assert_eq!(rows[1].content, "pondering");
        assert_eq!(
            rows[1].reasoning_payload.as_deref(),
            Some(r#"{"type":"reasoning","id":"rs_1"}"#)
        );
    }

    #[test]
    fn one_connection_serves_concurrent_callers() {
        use std::sync::Arc;

        // `Db` holds the connection behind a mutex it takes per call, so the same
        // handle can serve several writers and readers at once. The lock is never
        // held outside a method, which is what lets turns stream in parallel.
        let db = Arc::new(Db::open(":memory:").expect("open in-memory db"));
        let mut workers = Vec::new();
        for worker in 0..4 {
            let db = Arc::clone(&db);
            workers.push(std::thread::spawn(move || {
                let thread = db.create_thread(&format!("worker {worker}"), "high").expect("create");
                for index in 0..25 {
                    db.add_message(thread, KIND_USER, &format!("{worker}:{index}"))
                        .expect("add message");
                    assert_eq!(
                        db.load_messages(thread).expect("load messages").len(),
                        index + 1,
                        "each worker sees its own rows grow"
                    );
                }
                thread
            }));
        }
        let threads: Vec<i64> =
            workers.into_iter().map(|worker| worker.join().expect("join worker")).collect();

        assert_eq!(db.threads().expect("list threads").len(), 4, "no worker lost its thread");
        for thread in threads {
            assert_eq!(db.load_messages(thread).expect("messages").len(), 25);
        }
    }

    #[test]
    fn usage_rows_record_their_input_message_ids() {
        let db = Db::open(":memory:").expect("open in-memory db");
        let thread = db.create_thread("t", "high").expect("create thread");
        let user = db.add_message(thread, KIND_USER, "hello").expect("user");
        let assistant = db.add_message(thread, KIND_ASSISTANT, "hi").expect("assistant");

        db.add_usage(user, 10, 20, &[user, assistant]).expect("usage");
        db.add_usage(assistant, 30, 40, &[assistant]).expect("usage");

        let usages = db.load_usages(thread).expect("usages");
        assert_eq!(usages.len(), 2);
        assert_eq!(usages[0].message_ids, vec![user, assistant]);
        assert_eq!(usages[1].message_ids, vec![assistant]);
    }

    #[test]
    fn summary_hides_absorbed_rows_from_requests() {
        let db = Db::open(":memory:").expect("open in-memory db");
        let thread = db.create_thread("t", "high").expect("create thread");
        let user = db.add_message(thread, KIND_USER, "hello").expect("user");
        let assistant = db.add_message(thread, KIND_ASSISTANT, "hi").expect("assistant");
        let summary = db.add_message(thread, KIND_SUMMARY, "recap").expect("summary");

        db.compact_messages(&[user, assistant], summary).expect("compact");

        let visible = db.request_messages(thread).expect("request messages");
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].id, summary);
        assert_eq!(visible[0].kind, KIND_SUMMARY);
        assert_eq!(db.load_messages(thread).expect("transcript").len(), 3);
    }

    #[test]
    fn summary_usage_reports_unknown_context() {
        let db = Db::open(":memory:").expect("open in-memory db");
        let thread = db.create_thread("t", "high").expect("create thread");
        let user = db.add_message(thread, KIND_USER, "hello").expect("user");
        let summary = db.add_message(thread, KIND_SUMMARY, "recap").expect("summary");

        db.add_usage(user, 1_000, 200, &[user]).expect("usage");
        assert_eq!(db.latest_context_usage(thread).expect("usage"), Some(1_200));

        db.add_usage(summary, 50_000, 300, &[user]).expect("summary usage");
        assert_eq!(db.latest_context_usage(thread).expect("usage"), None);
    }

    #[test]
    fn compaction_preserves_the_newest_tail() {
        let db = Db::open(":memory:").expect("open in-memory db");
        let thread = db.create_thread("t", "high").expect("create thread");
        let first = db.add_message(thread, KIND_USER, &"x".repeat(40)).expect("first");
        let second = db.add_message(thread, KIND_ASSISTANT, &"x".repeat(40)).expect("second");
        let third = db.add_message(thread, KIND_USER, &"x".repeat(40)).expect("third");

        // Each row estimates 10 tokens; preserving 20 keeps the newest two.
        let eligible = db.compaction_messages(thread, 20).expect("eligible");
        assert_eq!(eligible.len(), 1);
        assert_eq!(eligible[0].id, first);

        let _ = (second, third);
    }

    #[test]
    fn compaction_keeps_the_preserved_tail_a_suffix() {
        let db = Db::open(":memory:").expect("open in-memory db");
        let thread = db.create_thread("t", "high").expect("create thread");
        let first = db.add_message(thread, KIND_USER, &"x".repeat(40)).expect("first");
        let second = db.add_message(thread, KIND_ASSISTANT, &"x".repeat(40)).expect("second");
        let _third = db.add_message(thread, KIND_USER, &"x".repeat(40)).expect("third");
        let _call = db.add_message(thread, KIND_TOOL_CALL, &"c".repeat(40)).expect("call");
        let _result = db.add_message(thread, KIND_TOOL_RESULT, &"r".repeat(40)).expect("result");

        // Each row estimates 10 tokens. Preserving 30 keeps the newest three rows
        // verbatim, tool rows included, so the fold range stays a prefix (ids 1..2)
        // instead of skipping the tool rows and leaving a hole behind the dialogue.
        let eligible = db.compaction_messages(thread, 30).expect("eligible");
        assert_eq!(
            eligible.iter().map(|message| message.id).collect::<Vec<_>>(),
            vec![first, second]
        );

        let summary = db.add_message(thread, KIND_SUMMARY, "recap").expect("summary");
        db.compact_messages(&[first, second], summary).expect("compact");
        db.check_compaction_integrity().expect("prefix intact");
    }

    #[test]
    fn compaction_folds_a_result_rather_than_separating_it_from_its_call() {
        let db = Db::open(":memory:").expect("open in-memory db");
        let thread = db.create_thread("t", "high").expect("create thread");
        let first = db.add_message(thread, KIND_USER, &"u".repeat(40)).expect("user");
        let call = db.add_tool_call(thread, "c1", "read_file", "{}").expect("call");
        let result =
            db.add_tool_result(thread, "c1", "read_file", &"r".repeat(40)).expect("result");

        // Preserving exactly the newest result would leave its call behind, and the
        // request builder drops orphan results, so the whole pair folds instead.
        let eligible = db.compaction_messages(thread, 10).expect("eligible");
        assert_eq!(
            eligible.iter().map(|message| message.id).collect::<Vec<_>>(),
            vec![first, call, result]
        );
    }

    #[test]
    fn request_messages_allows_a_preserved_tail_before_a_summary() {
        let db = Db::open(":memory:").expect("open in-memory db");
        let thread = db.create_thread("t", "high").expect("create thread");
        let first = db.add_message(thread, KIND_USER, "one").expect("first");
        let second = db.add_message(thread, KIND_ASSISTANT, "two").expect("second");
        let summary = db.add_message(thread, KIND_SUMMARY, "recap").expect("summary");
        db.compact_messages(&[first], summary).expect("fold the oldest only");

        // `second` is newer than nothing folded and sits before the summary row, so
        // the old guard would have refused the request; the relaxed read allows it.
        let visible = db.request_messages(thread).expect("relaxed request");
        assert_eq!(
            visible.iter().map(|message| message.id).collect::<Vec<_>>(),
            vec![summary, second]
        );
    }

    #[test]
    fn compaction_messages_is_an_id_prefix_of_request_messages() {
        let db = Db::open(":memory:").expect("open in-memory db");
        let thread = db.create_thread("t", "high").expect("create thread");
        let first = db.add_message(thread, KIND_USER, "one").expect("first");
        let second = db.add_message(thread, KIND_ASSISTANT, "two").expect("second");
        let summary = db.add_message(thread, KIND_SUMMARY, "recap").expect("summary");
        db.compact_messages(&[first], summary).expect("fold the oldest only");
        let third = db.add_message(thread, KIND_USER, "three").expect("third");

        // The summarizer's window has to be the reply's own beginning, in id order,
        // whichever tail the preserve budget keeps: that is what lets the provider
        // serve the fold window from the cache the replies already paid for.
        let mut eligible = db
            .compaction_messages(thread, 10)
            .expect("eligible")
            .iter()
            .map(|message| message.id)
            .collect::<Vec<_>>();
        let mut reply = db
            .request_messages(thread)
            .expect("reply")
            .iter()
            .map(|message| message.id)
            .collect::<Vec<_>>();
        eligible.sort_unstable();
        reply.sort_unstable();
        assert!(reply.starts_with(&eligible), "window {eligible:?} is not a prefix of {reply:?}");
        assert!(reply.contains(&third), "the preserved tail stays in the reply");
    }

    #[test]
    fn compaction_integrity_flags_a_leak() {
        let db = Db::open(":memory:").expect("open in-memory db");
        let thread = db.create_thread("t", "high").expect("create thread");
        let first = db.add_message(thread, KIND_USER, "one").expect("first");
        let second = db.add_message(thread, KIND_ASSISTANT, "two").expect("second");

        // Plant a hole behind the store's back: the older row stays 0 while the newer
        // one is folded. The audit must name the older row.
        db.connection()
            .execute(&format!("UPDATE message SET compacted_at = 1 WHERE id = {second}"), [])
            .expect("plant a leak");
        let err = db.check_compaction_integrity().expect_err("leak detected");
        assert!(err.to_string().contains(&format!("[{first}]")), "{err}");
    }

    #[test]
    fn compact_messages_refuses_to_leave_an_unfolded_hole() {
        let db = Db::open(":memory:").expect("open in-memory db");
        let thread = db.create_thread("t", "high").expect("create thread");
        let _first = db.add_message(thread, KIND_USER, "one").expect("first");
        let second = db.add_message(thread, KIND_ASSISTANT, "two").expect("second");
        let summary = db.add_message(thread, KIND_SUMMARY, "recap").expect("summary");

        // Folding `second` while `first` stays unfolded would leave a 0 row before a
        // folded row, so the write is rejected and rolled back.
        db.compact_messages(&[second], summary).expect_err("refuse the hole");
        let folded: i64 = db
            .connection()
            .query_row("SELECT compacted_at FROM message WHERE id = ?1", [second], |row| row.get(0))
            .expect("read back");
        assert_eq!(folded, 0, "the rejected update rolled back");
    }

    #[test]
    fn compaction_integrity_flags_a_fold_into_a_plain_message() {
        let db = Db::open(":memory:").expect("open in-memory db");
        let thread = db.create_thread("t", "high").expect("create thread");
        let first = db.add_message(thread, KIND_USER, "one").expect("first");
        let second = db.add_message(thread, KIND_ASSISTANT, "two").expect("second");

        // A pointer at a live row that is not a summary hides history behind
        // nothing; the audit must name the pair, not the prefix rule.
        db.connection()
            .execute(&format!("UPDATE message SET compacted_at = {second} WHERE id = {first}"), [])
            .expect("plant a bad pointer");
        let err = db.check_compaction_integrity().expect_err("bad pointer detected");
        assert!(err.to_string().contains(&format!("{first} -> {second}")), "{err}");
    }

    #[test]
    fn compaction_integrity_flags_a_fold_into_a_missing_row() {
        let db = Db::open(":memory:").expect("open in-memory db");
        let thread = db.create_thread("t", "high").expect("create thread");
        let first = db.add_message(thread, KIND_USER, "one").expect("first");

        let summary = db.add_message(thread, KIND_SUMMARY, "recap").expect("summary");
        db.connection()
            .execute(&format!("UPDATE message SET compacted_at = {summary} WHERE id = {first}"), [])
            .expect("fold first");
        // Deleting the summary behind the store's back leaves the pointer dangling.
        db.connection()
            .execute(&format!("DELETE FROM message WHERE id = {summary}"), [])
            .expect("delete the summary");
        let err = db.check_compaction_integrity().expect_err("missing summary detected");
        assert!(err.to_string().contains(&format!("{first} -> {summary}")), "{err}");
    }

    #[test]
    fn rewinding_uncovers_the_rows_the_summary_hid() {
        let db = Db::open(":memory:").expect("open in-memory db");
        let thread = db.create_thread("t", "high").expect("create thread");
        let first = db.add_message(thread, KIND_USER, "one").expect("first");
        let second = db.add_message(thread, KIND_ASSISTANT, "two").expect("second");
        let summary = db.add_message(thread, KIND_SUMMARY, "recap").expect("summary");
        db.compact_messages(&[first, second], summary).expect("compact");

        // The rewind drops the summary, so the pointer is cleared and the folded
        // rows come back into the request instead of vanishing behind a hole.
        db.rewind_to(thread, second).expect("rewind");
        db.check_compaction_integrity().expect("pointers cleared");
        let visible: Vec<i64> = db
            .request_messages(thread)
            .expect("request messages")
            .iter()
            .map(|message| message.id)
            .collect();
        assert_eq!(visible, vec![first, second]);
    }

    #[test]
    fn healing_a_pointer_to_a_deleted_summary_uncovers_the_rows() {
        let db = Db::open(":memory:").expect("open in-memory db");
        let thread = db.create_thread("t", "high").expect("create thread");
        let first = db.add_message(thread, KIND_USER, "one").expect("first");
        let second = db.add_message(thread, KIND_ASSISTANT, "two").expect("second");
        let summary = db.add_message(thread, KIND_SUMMARY, "recap").expect("summary");
        db.compact_messages(&[first, second], summary).expect("compact");
        db.connection()
            .execute(&format!("DELETE FROM message WHERE id = {summary}"), [])
            .expect("delete the summary");

        db.check_compaction_integrity().expect_err("dangling pointer detected");
        clear_dangling_folds(&db.connection()).expect("heal");
        db.check_compaction_integrity().expect("pointers healed");
        let visible: Vec<i64> = db
            .request_messages(thread)
            .expect("request messages")
            .iter()
            .map(|message| message.id)
            .collect();
        assert_eq!(visible, vec![first, second]);
    }

    #[test]
    fn run_sql_reports_rows_and_affected_counts() {
        let db = Db::open(":memory:").expect("open in-memory db");
        let report = db
            .run_sql(
                "CREATE TABLE IF NOT EXISTS probe (id INTEGER PRIMARY KEY, name TEXT);\n\
                 INSERT INTO probe (name) VALUES ('Ada');\n\
                 INSERT INTO probe (name) VALUES ('Grace');\n\
                 SELECT id, name FROM probe ORDER BY id;",
            )
            .expect("run sql");
        assert_eq!(report.matches("1 row(s) affected").count(), 2, "{report}");
        assert!(report.contains("id | name"), "{report}");
        assert!(report.contains("1 | Ada"), "{report}");
        assert!(report.contains("2 | Grace"), "{report}");
        assert!(report.contains("2 row(s)"), "{report}");
    }

    #[test]
    fn run_sql_reports_a_broken_statement_as_text() {
        let db = Db::open(":memory:").expect("open in-memory db");
        let report = db.run_sql("NOT VALID SQL").expect("run sql");
        assert!(report.starts_with("error:"), "{report}");
    }

    #[test]
    fn rename_and_delete_thread() {
        let db = Db::open(":memory:").expect("open in-memory db");
        let id = db.create_thread("old", "high").expect("create thread");
        let message = db.add_message(id, KIND_USER, "hi").expect("add message");
        db.add_usage(message, 10, 20, &[message]).expect("add usage");

        db.rename_thread(id, "new").expect("rename");
        let rows = db.threads().expect("list threads");
        assert_eq!(rows[0].title, "new");

        db.delete_thread(id).expect("delete");
        assert!(db.threads().expect("list threads").is_empty());
        assert!(db.load_messages(id).expect("list messages").is_empty());
        let orphaned: i64 = db
            .connection()
            .query_row("SELECT COUNT(*) FROM request_usage", [], |row| row.get(0))
            .expect("count usage");
        assert_eq!(orphaned, 0, "usage should cascade away with the thread");
    }

    #[test]
    fn migrates_the_legacy_session_table() {
        let conn = Connection::open_in_memory().expect("open conn");
        conn.execute_batch(
            r#"
			PRAGMA user_version = 16;
			CREATE TABLE session (
				id INTEGER PRIMARY KEY AUTOINCREMENT,
				title TEXT NOT NULL DEFAULT '',
				custom_instructions TEXT NOT NULL DEFAULT '',
				shared_directories TEXT NOT NULL DEFAULT '[]',
				pinned INTEGER NOT NULL DEFAULT 0,
				reasoning_effort TEXT NOT NULL DEFAULT 'none',
				tools INTEGER NOT NULL DEFAULT 0,
				kind INTEGER NOT NULL DEFAULT 1
			);
			CREATE TABLE message (
				id INTEGER PRIMARY KEY AUTOINCREMENT,
				session_id INTEGER NOT NULL REFERENCES session(id) ON DELETE CASCADE,
				content TEXT NOT NULL,
				made_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
				compacted_at INTEGER NOT NULL DEFAULT 0,
				kind INTEGER NOT NULL,
				tool_call_id TEXT DEFAULT NULL,
				tool_name TEXT DEFAULT NULL,
				reasoning_payload TEXT DEFAULT NULL
			);
			INSERT INTO session (title) VALUES ('kept');
			INSERT INTO message (session_id, content, kind) VALUES (1, 'hi', 1);
			"#,
        )
        .expect("build legacy schema");

        let db = Db::init(conn).expect("migrate");
        let threads = db.threads().expect("list threads");
        assert_eq!(threads.len(), 1);
        assert_eq!(threads[0].title, "kept");
        assert_eq!(db.load_messages(threads[0].id).expect("messages").len(), 1);

        assert!(!table_exists(&db.connection(), "session").expect("session gone"));
        assert!(!column_exists(&db.connection(), "thread", "custom_instructions").expect("column"));
        assert!(!column_exists(&db.connection(), "thread", "shared_directories").expect("column"));
        assert!(column_exists(&db.connection(), "thread", "rules").expect("rules column"));
        assert!(column_exists(&db.connection(), "thread", "preset").expect("preset column"));
        assert!(column_exists(&db.connection(), "thread", "profile").expect("profile column"));
        assert!(db.thread_rules(threads[0].id).expect("rules").is_empty());
        let (preset, profile) = db.thread_selection(threads[0].id).expect("selection");
        assert!(preset.is_empty(), "legacy threads keep no preset");
        assert_eq!(profile, "automatic");

        // The rewritten foreign key still cascades after the rename.
        db.delete_thread(threads[0].id).expect("delete");
        let remaining: i64 = db
            .connection()
            .query_row("SELECT COUNT(*) FROM message", [], |row| row.get(0))
            .expect("count");
        assert_eq!(remaining, 0);
    }

    #[test]
    fn thread_rules_round_trip() {
        let db = Db::open(":memory:").expect("open in-memory db");
        let id = db.create_thread("t", "high").expect("create thread");
        assert!(db.thread_rules(id).expect("rules").is_empty());

        let selected = vec!["rule-a".to_owned(), "rule-b".to_owned()];
        db.set_thread_rules(id, &selected).expect("set rules");
        assert_eq!(db.thread_rules(id).expect("rules"), selected);
    }

    #[test]
    fn thread_selection_round_trip() {
        let db = Db::open(":memory:").expect("open in-memory db");
        let id = db.create_thread("t", "high").expect("create thread");
        assert_eq!(
            db.thread_selection(id).expect("selection"),
            (String::new(), "automatic".to_owned())
        );

        db.set_thread_selection(id, "preset-1", "restricted").expect("set selection");
        assert_eq!(
            db.thread_selection(id).expect("selection"),
            ("preset-1".to_owned(), "restricted".to_owned())
        );
    }

    #[test]
    fn thread_profile_round_trips_through_load_and_save() {
        let db = Db::open(":memory:").expect("open in-memory db");
        let id = db.create_thread("t", "high").expect("create thread");
        db.set_thread_selection(id, "", "restricted").expect("set selection");

        let mut thread = db.load_threads().expect("load").pop().expect("thread");
        assert_eq!(thread.profile, Profile::Restricted);

        thread.profile = Profile::Minimal;
        db.save_thread(&thread).expect("save");
        assert_eq!(db.thread_selection(id).expect("selection").1, "minimal");
    }

    #[test]
    fn threads_sort_by_last_message() {
        let db = Db::open(":memory:").expect("open in-memory db");
        let first = db.create_thread("first", "high").expect("first");
        let second = db.create_thread("second", "high").expect("second");
        db.add_message(first, KIND_USER, "a").expect("message");
        db.add_message(second, KIND_USER, "b").expect("message");

        // The older thread received the newest message, so it now leads the list.
        db.add_message(first, KIND_ASSISTANT, "c").expect("message");
        let threads = db.threads().expect("list threads");
        let ids: Vec<i64> = threads.iter().map(|thread| thread.id).collect();
        assert_eq!(ids, vec![first, second]);
        assert!(threads[0].last_at.is_some(), "a messaged thread has a time");
    }

    #[test]
    fn pinned_threads_are_flagged() {
        let db = Db::open(":memory:").expect("open in-memory db");
        let thread = db.create_thread("t", "high").expect("create");
        db.add_message(thread, KIND_USER, "hi").expect("message");

        assert!(!db.threads().expect("list")[0].pinned, "a fresh thread is not pinned");
        db.set_thread_pinned(thread, true).expect("pin");
        assert!(db.threads().expect("list")[0].pinned, "the thread is now pinned");
        db.set_thread_pinned(thread, false).expect("unpin");
        assert!(!db.threads().expect("list")[0].pinned, "and unpinned again");
    }

    #[test]
    fn adds_rules_to_a_version_17_database() {
        let conn = Connection::open_in_memory().expect("open conn");
        conn.execute_batch(
            r#"
			PRAGMA user_version = 17;
			CREATE TABLE thread (
				id INTEGER PRIMARY KEY AUTOINCREMENT,
				title TEXT NOT NULL DEFAULT '',
				pinned INTEGER NOT NULL DEFAULT 0,
				reasoning_effort TEXT NOT NULL DEFAULT 'none',
				tools INTEGER NOT NULL DEFAULT 0,
				kind INTEGER NOT NULL DEFAULT 1
			);
			INSERT INTO thread (title) VALUES ('kept');
			"#,
        )
        .expect("build version 17 schema");

        let db = Db::init(conn).expect("migrate");
        let threads = db.threads().expect("list threads");
        assert_eq!(threads.len(), 1);
        assert_eq!(threads[0].title, "kept");
        assert_eq!(threads[0].last_at, None, "a thread without messages has no time");
        assert!(db.thread_rules(threads[0].id).expect("rules").is_empty());
        let (preset, profile) = db.thread_selection(threads[0].id).expect("selection");
        assert!(preset.is_empty());
        assert_eq!(profile, "automatic");
    }

    #[test]
    fn messages_carry_a_timestamp() {
        let db = Db::open(":memory:").expect("open in-memory db");
        let thread = db.create_thread("t", "high").expect("create thread");
        db.add_message(thread, KIND_USER, "hi").expect("add message");

        let rows = db.load_messages(thread).expect("messages");
        assert!(!rows[0].made_at.is_empty(), "a stored row has its insertion time");
    }

    #[test]
    fn direct_edit_keeps_the_turn() {
        let db = Db::open(":memory:").expect("open in-memory db");
        let thread = db.create_thread("t", "high").expect("create thread");
        let user = db.add_message(thread, KIND_USER, "typo").expect("user");
        db.add_message(thread, KIND_ASSISTANT, "reply").expect("assistant");

        db.update_message_content(user, "fixed").expect("edit");

        let rows = db.load_messages(thread).expect("messages");
        assert_eq!(rows.len(), 2, "a direct edit does not rewind the turn");
        assert_eq!(rows[0].content, "fixed");
        assert_eq!(rows[0].kind, KIND_USER);
    }

    #[test]
    fn editing_a_prompt_rewinds_the_turn() {
        let db = Db::open(":memory:").expect("open in-memory db");
        let thread = db.create_thread("t", "high").expect("create thread");
        let user = db.add_message(thread, KIND_USER, "first").expect("user");
        let assistant = db.add_message(thread, KIND_ASSISTANT, "reply").expect("assistant");
        let follow_up = db.add_message(thread, KIND_USER, "second").expect("user");
        db.add_usage(user, 10, 5, &[user]).expect("usage");
        db.add_usage(follow_up, 20, 6, &[user, assistant, follow_up]).expect("usage");

        db.update_user_message(user, "edited").expect("edit");
        db.rewind_to(thread, user).expect("rewind");

        let rows = db.load_messages(thread).expect("messages");
        assert_eq!(rows.len(), 1, "only the edited prompt survives");
        assert_eq!(rows[0].id, user);
        assert_eq!(rows[0].content, "edited");
        assert!(rows.iter().all(|row| row.id != assistant));
        assert!(db.latest_usage(thread).expect("usage").is_none(), "stale usage is dropped");
    }

    #[test]
    fn latest_usage_skips_summaries() {
        let db = Db::open(":memory:").expect("open in-memory db");
        let thread = db.create_thread("t", "high").expect("create thread");
        let user = db.add_message(thread, KIND_USER, "hi").expect("user");
        let summary = db.add_message(thread, KIND_SUMMARY, "recap").expect("summary");

        db.add_usage(user, 1_000, 200, &[user]).expect("usage");
        assert_eq!(db.latest_usage(thread).expect("usage"), Some((1_000, 200)));

        db.add_usage(summary, 50_000, 300, &[user]).expect("summary usage");
        assert_eq!(
            db.latest_usage(thread).expect("usage"),
            Some((1_000, 200)),
            "a recap describes the pre-compaction prompt, not the live context"
        );
    }

    #[test]
    fn dangling_tool_calls_are_closed() {
        let db = Db::open(":memory:").expect("open in-memory db");
        let thread = db.create_thread("t", "high").expect("create thread");
        db.add_tool_call(thread, "call_1", "terminal", r#"{"command":"ls"}"#).expect("call");

        let dangling = db.dangling_tool_calls(thread).expect("dangling");
        assert_eq!(dangling, vec![("call_1".to_owned(), "terminal".to_owned())]);

        db.add_tool_result(thread, "call_1", "terminal", "file").expect("result");
        assert!(db.dangling_tool_calls(thread).expect("dangling").is_empty());

        db.add_tool_call(thread, "call_2", "terminal", "{}").expect("call");
        db.close_dangling_tools(thread).expect("close");
        let results = db.load_messages(thread).expect("messages");
        assert_eq!(results.iter().filter(|m| m.kind == KIND_TOOL_RESULT).count(), 2);
    }

    #[test]
    fn presets_round_trip_in_order() {
        let db = Db::open(":memory:").expect("open in-memory db");
        assert!(db.presets().expect("presets").is_empty());

        let first = Preset { id: "p1".to_owned(), name: "One".to_owned(), ..Preset::default() };
        let mut second =
            Preset { id: "p2".to_owned(), name: "Two".to_owned(), ..Preset::default() };
        second.api = ApiKind::ChatCompletions;
        second.auto_compact_reasoning_effort = "high".to_owned();
        second.supports_vision = true;
        db.set_preset(&first).expect("set first preset");
        db.set_preset(&second).expect("set second preset");

        let stored = db.presets().expect("presets");
        let ids: Vec<&str> = stored.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, vec!["p1", "p2"]);
        assert_eq!(stored[1].api, ApiKind::ChatCompletions);
        assert_eq!(stored[1].auto_compact_reasoning_effort, "high");
        assert!(!stored[0].supports_vision, "the default stays text-only");
        assert!(stored[1].supports_vision, "vision is remembered");
    }

    #[test]
    fn delete_all_threads_clears_conversations_but_keeps_presets() {
        let db = Db::open(":memory:").expect("open in-memory db");
        let preset = Preset { id: "p1".to_owned(), name: "One".to_owned(), ..Preset::default() };
        db.set_preset(&preset).expect("set preset");
        let first = db.create_thread("one", "high").expect("create thread");
        let second = db.create_thread("two", "high").expect("create thread");
        let message = db.add_message(first, KIND_USER, "hi").expect("add message");
        db.add_usage(message, 10, 20, &[message]).expect("add usage");
        db.add_picture(first, message, &picture(message, "first.png")).expect("add picture");
        let project = db.create_project("Folder").expect("create project");
        db.set_thread_project(first, project).expect("group thread");

        db.delete_all_threads().expect("delete all threads");
        assert!(db.threads().expect("list threads").is_empty());
        assert!(db.load_messages(first).expect("messages").is_empty());
        assert!(db.load_messages(second).expect("messages").is_empty());
        assert!(db.pictures(first).expect("pictures").is_empty(), "pixels go too");
        let usage: i64 = db
            .connection()
            .query_row("SELECT COUNT(*) FROM request_usage", [], |row| row.get(0))
            .expect("count usage");
        assert_eq!(usage, 0, "usage rows are cleared with the conversation");
        assert!(db.projects().expect("projects").is_empty(), "a full reset drops the folders");
        assert_eq!(db.presets().expect("presets").len(), 1, "presets survive");
    }

    fn temp_path(tag: &str) -> std::path::PathBuf {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        std::env::temp_dir().join(format!("feline-{tag}-{}-{stamp}.db", std::process::id()))
    }

    #[test]
    fn export_writes_a_file_that_inspects_as_this_database() {
        let db = Db::open(":memory:").expect("open in-memory db");
        let thread = db.create_thread("one", "high").expect("create thread");
        let message = db.add_message(thread, KIND_USER, "hi").expect("add message");
        db.add_usage(message, 10, 20, &[message]).expect("add usage");

        let path = temp_path("export");
        let text = path.to_string_lossy().to_string();
        db.export_to(&text).expect("export");

        let summary = inspect_database(&text).expect("inspect the export");
        assert_eq!(summary, format!("1 threads and 1 messages (schema {SCHEMA_VERSION})"));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn export_refuses_an_existing_path_and_leaves_it_alone() {
        let db = Db::open(":memory:").expect("open in-memory db");
        let path = temp_path("occupied");
        let text = path.to_string_lossy().to_string();
        db.export_to(&text).expect("first export");
        let before = std::fs::read(&path).expect("read the first export");

        // Whatever SQLite objects with, the file core did not create must survive.
        let _ = db.export_to(&text).expect_err("a second export to the same path must be refused");
        assert_eq!(
            std::fs::read(&path).expect("read the first export back"),
            before,
            "the existing file is untouched"
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn inspect_refuses_a_file_that_is_not_a_database() {
        let path = temp_path("refused");
        std::fs::write(&path, b"not a database").expect("write the decoy");
        let text = path.to_string_lossy().to_string();
        let error = inspect_database(&text).expect_err("a plain file must be refused");
        assert!(
            format!("{error:#}").contains("not a database"),
            "the refusal names the reason: {error:#}"
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn projects_group_threads_and_order_by_activity() {
        let db = Db::open(":memory:").expect("open in-memory db");
        let alpha = db.create_project("Alpha").expect("create alpha");
        let beta = db.create_project("Beta").expect("create beta");
        let one = db.create_thread("one", "high").expect("create thread");
        let two = db.create_thread("two", "high").expect("create thread");
        db.set_thread_project(one, alpha).expect("move one");
        db.set_thread_project(two, beta).expect("move two");
        db.add_message(one, KIND_USER, "a").expect("message in alpha");
        db.add_message(two, KIND_USER, "b").expect("message in beta");

        let projects = db.projects().expect("projects");
        assert_eq!(
            projects.iter().map(|project| project.id).collect::<Vec<_>>(),
            vec![beta, alpha]
        );
        assert!(projects[0].last_at.is_some(), "a used project carries its latest message time");

        // Activity in alpha's thread brings it to the front.
        db.add_message(one, KIND_ASSISTANT, "c").expect("newer message");
        let projects = db.projects().expect("projects");
        assert_eq!(projects[0].id, alpha);

        let threads = db.load_threads().expect("threads");
        assert_eq!(
            threads.iter().find(|thread| thread.id == one).map(|thread| thread.project_id),
            Some(alpha)
        );
        assert_eq!(
            threads.iter().find(|thread| thread.id == two).map(|thread| thread.project_id),
            Some(beta)
        );
    }

    #[test]
    fn delete_project_keeps_its_threads_ungrouped() {
        let db = Db::open(":memory:").expect("open in-memory db");
        let project = db.create_project("Folder").expect("create project");
        let thread = db.create_thread("t", "high").expect("create thread");
        db.set_thread_project(thread, project).expect("move thread");
        let message = db.add_message(thread, KIND_USER, "hi").expect("message");

        db.delete_project(project).expect("delete project");
        assert!(db.projects().expect("projects").is_empty());
        assert_eq!(db.load_messages(thread).expect("messages").len(), 1, "the transcript survives");
        assert_eq!(
            db.load_thread(thread).expect("load thread").expect("thread").project_id,
            0,
            "the thread returns to the ungrouped list"
        );
        let _ = message;
    }

    #[test]
    fn thread_project_round_trips_through_save_thread() {
        let db = Db::open(":memory:").expect("open in-memory db");
        let thread = db.create_thread("t", "high").expect("create thread");
        let project = db.create_project("Folder").expect("create project");
        let mut loaded = db.load_thread(thread).expect("load").expect("thread");
        assert_eq!(loaded.project_id, 0, "a fresh thread has no project");

        loaded.project_id = project;
        db.save_thread(&loaded).expect("save");
        assert_eq!(db.load_thread(thread).expect("reload").expect("thread").project_id, project);
    }

    #[test]
    fn adds_projects_to_a_version_25_database() {
        let conn = Connection::open_in_memory().expect("open conn");
        conn.execute_batch(
            r#"
			PRAGMA user_version = 25;
			CREATE TABLE thread (
				id INTEGER PRIMARY KEY AUTOINCREMENT,
				title TEXT NOT NULL DEFAULT '',
				pinned INTEGER NOT NULL DEFAULT 0,
				preset TEXT NOT NULL DEFAULT '',
				profile TEXT NOT NULL DEFAULT 'automatic',
				rules TEXT NOT NULL DEFAULT '[]',
				reasoning_effort TEXT NOT NULL DEFAULT 'none',
				pending_prompt TEXT NOT NULL DEFAULT '',
				instructions TEXT NOT NULL DEFAULT '',
				summary_instructions TEXT NOT NULL DEFAULT '',
				prompt_label TEXT NOT NULL DEFAULT '',
				answer_label TEXT NOT NULL DEFAULT '',
				max_words INTEGER NOT NULL DEFAULT 0,
				max_paragraphs INTEGER NOT NULL DEFAULT 0,
				tools INTEGER NOT NULL DEFAULT 0,
				kind INTEGER NOT NULL DEFAULT 1
			);
			INSERT INTO thread (title) VALUES ('kept');
			"#,
        )
        .expect("build version 25 schema");

        let db = Db::init(conn).expect("migrate");
        assert!(table_exists(&db.connection(), "project").expect("project table"));
        assert!(column_exists(&db.connection(), "thread", "project").expect("project column"));
        let threads = db.load_threads().expect("load threads");
        assert_eq!(threads.len(), 1);
        assert_eq!(threads[0].title, "kept");
        assert_eq!(threads[0].project_id, 0, "existing threads start ungrouped");
    }

    fn picture(message_id: i64, caption: &str) -> Picture {
        let source = image::RgbaImage::from_pixel(400, 300, image::Rgba([201, 129, 172, 255]));
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(source)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .expect("encode png");
        let normalised =
            crate::utils::picture::normalise(&png, None, "test.png").expect("normalise");
        Picture {
            id: 0,
            message_id,
            caption: caption.to_owned(),
            width: normalised.width,
            height: normalised.height,
            sha256: normalised.sha256,
            data: normalised.data,
        }
    }

    #[test]
    fn pictures_round_trip_and_cascade_with_the_message() {
        let db = Db::open(":memory:").expect("open in-memory db");
        let thread = db.create_thread("t", "high").expect("create thread");
        let message = db.add_message(thread, KIND_TOOL_RESULT, "looked").expect("message");
        let page = picture(message, "page.png (crop)");
        db.add_picture(thread, message, &page).expect("add picture");

        let stored = db.pictures(thread).expect("pictures");
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].message_id, message);
        assert_eq!(stored[0].caption, "page.png (crop)");
        assert_eq!((stored[0].width, stored[0].height), (400, 300));
        assert_eq!(stored[0].data, page.data, "the stored bytes are the derivative itself");

        db.delete_thread(thread).expect("delete thread");
        assert!(
            db.pictures(thread).expect("pictures after delete").is_empty(),
            "the cascade covers pixels"
        );
    }

    #[test]
    fn add_picture_refuses_bytes_that_are_not_a_derivative() {
        let db = Db::open(":memory:").expect("open in-memory db");
        let thread = db.create_thread("t", "high").expect("create thread");
        let message = db.add_message(thread, KIND_TOOL_RESULT, "looked").expect("message");
        let mut smuggled = picture(message, "page.png");
        smuggled.data = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];

        let err =
            db.add_picture(thread, message, &smuggled).expect_err("a PNG source must be refused");
        assert!(err.to_string().contains("JPEG"), "{err}");
        assert!(db.pictures(thread).expect("pictures").is_empty(), "nothing is stored");

        smuggled.data = vec![0xff, 0xd8, 0xff, 0x00];
        let err = db
            .add_picture(thread, message, &smuggled)
            .expect_err("a truncated JPEG must be refused");
        assert!(err.to_string().contains("header"), "{err}");
    }

    #[test]
    fn compaction_clears_only_the_folded_rows_pictures() {
        let db = Db::open(":memory:").expect("open in-memory db");
        let thread = db.create_thread("t", "high").expect("create thread");
        let folded = db.add_message(thread, KIND_USER, "first").expect("first");
        let kept = db.add_message(thread, KIND_ASSISTANT, "second").expect("second");
        db.add_picture(thread, folded, &picture(folded, "old.png")).expect("picture on folded row");
        db.add_picture(thread, kept, &picture(kept, "new.png")).expect("picture on kept row");

        let summary = db.add_message(thread, KIND_SUMMARY, "recap").expect("summary");
        db.compact_messages(&[folded], summary).expect("compact");

        let stored = db.pictures(thread).expect("pictures");
        assert_eq!(stored.len(), 1, "only the folded row's pixels are dropped");
        assert_eq!(stored[0].message_id, kept);
        assert_eq!(stored[0].caption, "new.png");
    }
}
