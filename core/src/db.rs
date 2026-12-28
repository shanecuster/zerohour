//! SQLite storage: the schema, migrations, and every read/write the app does.
//!
//! The rest of the app never writes SQL; it calls methods on [`Db`] like `insert_item` or
//! `complete_task`. Keeping all SQL in one file means a schema change only touches this file.
//!
//! **Migrations.** The database remembers which schema changes it has already applied (in the
//! `schema_migrations` table). On every start we apply any newer ones, in order. To change the
//! schema later (e.g. adding tags), append a new entry to [`MIGRATIONS`] — never edit an old
//! one, because existing databases have already run it.
//!
//! **Sync.** The sync bookkeeping SQL (the `sync_docs` table) lives in `sync/store.rs`, behind
//! the `sync` feature, so local-only builds don't even compile it. It reuses the helpers below,
//! which is why a few of them are `pub(crate)` (visible inside this crate only).
//!
//! **Reminders.** The `reminders_sent` table (migration 4) is the desktop `zerohour remind`
//! command's memory of what it already showed. It is per device and never synced, like
//! `settings`.
//!
//! **Formats.** Calendar dates are stored as `YYYY-MM-DD` text, due times as local `HH:MM`. Timestamps are stored as UTC in
//! RFC 3339 text (`2026-10-08T14:03:00Z`). Text sorts correctly and is easy to read with the
//! `sqlite3` command-line tool when debugging.

use std::path::{Path, PathBuf};

use chrono::{DateTime, NaiveDate, NaiveDateTime, NaiveTime, Utc};
use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::model::{
    Completion, DerivedId, Item, Kind, Priority, RepeatRule, derived_id, next_updated_at,
};
use crate::repeat::{event_range, is_overdue, next_instance_date, within_series};

/// Everything that can go wrong in the storage layer.
///
/// `thiserror` writes the boring parts: `#[error("...")]` is the message shown to the user, and
/// `#[from]` lets the `?` operator turn a `rusqlite::Error` into a `DbError` automatically.
#[derive(Debug, thiserror::Error)]
pub enum DbError {
    /// An error from SQLite itself (file not a database, disk full, locked, ...).
    #[error("database error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    /// The data dir or the database file couldn't be created/opened.
    #[error("can't open the database at {path}: {reason}")]
    Open { path: PathBuf, reason: String },
    /// A row contained text we couldn't understand (e.g. an unknown priority).
    #[error("bad data in the database: {0}")]
    BadData(String),
    /// Tried to act on an item id that doesn't exist (or is deleted).
    #[error("item not found: {0}")]
    NotFound(String),
}

/// Short alias so function signatures read `Result<Item>` instead of `Result<Item, DbError>`.
pub type Result<T> = std::result::Result<T, DbError>;

/// What [`Db::undo_delete`] or [`Db::undo_complete`] did. Undo is only possible while the
/// change is still on this device; the two refusals leave everything exactly as it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UndoOutcome {
    /// The change was taken back.
    Undone,
    /// The change already reached the server (or came from another device), so it can't be
    /// taken back: sync would bring it back at the next sync (see `sync::merge`).
    AlreadySynced,
    /// The item is no longer in the state the undo expects (not deleted, not completed, or
    /// the repeating task's next instance was changed since), so there is nothing safe to undo.
    ChangedSince,
}

/// Every schema change ever made, in order. Each entry is (version number, SQL to run).
///
/// Version 1 is the initial schema; version 2 adds the sync bookkeeping table; version 3 adds
/// the optional due time; version 4 adds the desktop reminder log; version 5 (from an
/// earlier test build) adds the stop marker and an unused column; version 6 adds end dates;
/// version 7 adds the location.
/// NEVER edit an entry once released; add a new one instead.
const MIGRATIONS: &[(i64, &str)] = &[
    (
        1,
        "
    -- One row per task or event. Tasks and events share the table (see model::Item).
    CREATE TABLE items (
        id              TEXT PRIMARY KEY,      -- UUID, unique across devices
        kind            TEXT NOT NULL,         -- 'task' | 'event'
        title           TEXT NOT NULL,
        notes           TEXT,                  -- NULL = no notes
        priority        TEXT NOT NULL,         -- 'low' | 'medium' | 'high'
        date            TEXT,                  -- YYYY-MM-DD, NULL = no date
        repeat          TEXT NOT NULL,         -- see RepeatRule::to_db_string
        keep_after_pass INTEGER NOT NULL DEFAULT 0,
        completed_at    TEXT,                  -- RFC 3339 UTC, NULL = open
        created_at      TEXT NOT NULL,
        updated_at      TEXT NOT NULL,
        deleted         INTEGER NOT NULL DEFAULT 0
    );

    -- One row per completed task. All statistics are computed from this log.
    CREATE TABLE completions (
        id                TEXT PRIMARY KEY,
        item_id           TEXT NOT NULL,
        completed_at      TEXT NOT NULL,
        title_snapshot    TEXT NOT NULL,
        priority_snapshot TEXT NOT NULL,
        was_overdue       INTEGER NOT NULL
    );
    CREATE INDEX completions_completed_at ON completions (completed_at);

    -- Simple key/value settings (theme, icon mode, ...).
    CREATE TABLE settings (
        key   TEXT PRIMARY KEY,
        value TEXT NOT NULL
    );
    ",
    ),
    (
        2,
        "
    -- Sync bookkeeping (phase 2). One row per document this device has seen on, or pushed
    -- to, the CouchDB server. Purely additive: no existing table or column changes, and a
    -- database that never syncs simply leaves this table empty. Created in every build (with
    -- or without the `sync` feature) so one database file works with both kinds of build.
    CREATE TABLE sync_docs (
        doc_id            TEXT PRIMARY KEY,  -- 'item:<uuid>' or 'completion:<uuid>'
        rev               TEXT NOT NULL,     -- CouchDB _rev we last saw or wrote
        synced_updated_at TEXT               -- updated_at of the version that rev holds
    );
    ",
    ),
    (
        3,
        "
    -- Optional due time for tasks, as LOCAL wall-clock time 'HH:MM' (not UTC): '14:00' means
    -- 2 PM wherever you are. NULL = no time (the whole due day counts). Additive: existing
    -- rows get NULL, and older builds that don't know the column simply never read it.
    ALTER TABLE items ADD COLUMN due_time TEXT;
    ",
    ),
    (
        4,
        "
    -- The reminders the desktop `zerohour remind` command has already shown, so a command
    -- that runs every minute shows each one only once. Purely additive, and local to this
    -- device: it is never synced (each device shows its own notifications). Apps that schedule
    -- alarms (Android) simply leave it empty.
    CREATE TABLE reminders_sent (
        key     TEXT PRIMARY KEY,  -- reminders::Reminder::key(), e.g. '<uuid>|Due|2026-10-26T14:00'
        fire_at TEXT NOT NULL,     -- the reminder's local wall-clock time 'YYYY-MM-DDTHH:MM'
        sent_at TEXT NOT NULL      -- when it was shown, RFC 3339 UTC
    );
    ",
    ),
    // Migration 5 came from a test build of an earlier design ("remind N days before"), and
    // real databases already have it applied, so it stays exactly as it was (a migration is
    // never edited once a database has run it). Of its two columns:
    // - `reminders_stopped_for` is used (see `Item::reminders_stopped_for`);
    // - `remind_days_before` is NOT used: no build reads or writes it any more, and it stays
    //   NULL. SQLite columns can't simply be dropped without rebuilding the table, and an
    //   unused nullable column costs nothing, so it is left alone.
    (
        5,
        "
    -- Daily reminders before an event (see Item::remind_days_before), and the occurrence
    -- they were stopped for (Item::reminders_stopped_for, 'YYYY-MM-DD'). NULL = off / not
    -- stopped. Purely additive: existing rows get NULL, and older builds that don't know
    -- the columns never read them (their INSERT and UPDATE statements name their columns,
    -- so they leave these alone).
    ALTER TABLE items ADD COLUMN remind_days_before INTEGER;
    ALTER TABLE items ADD COLUMN reminders_stopped_for TEXT;
    ",
    ),
    (
        6,
        "
    -- The last day of an item's range, 'YYYY-MM-DD' (see Item::end_date): an event that runs
    -- from its date through this day (with a daily reminder on each day), or the last day a
    -- repeating task repeats. NULL = no end. Purely additive: existing rows get NULL, and
    -- older builds never read it (their statements name their columns).
    ALTER TABLE items ADD COLUMN end_date TEXT;
    ",
    ),
    (
        7,
        "
    -- Where a task or event takes place, one line of free text (see Item::location). NULL =
    -- no location. Purely additive: existing rows get NULL, and older builds never read it
    -- (their statements name their columns).
    ALTER TABLE items ADD COLUMN location TEXT;
    ",
    ),
];

/// The column list for `items`, in the order [`item_from_row`] expects.
/// Keeping it in one constant means SELECTs can't get out of sync with the row reader.
pub(crate) const ITEM_COLUMNS: &str = "id, kind, title, notes, priority, date, repeat, keep_after_pass, \
                            completed_at, created_at, updated_at, deleted, due_time, \
                            end_date, reminders_stopped_for, location";

/// Well-known keys for the settings table, so typos become compile errors instead of bugs.
pub mod settings_keys {
    /// Name of the chosen theme, e.g. "Everforest".
    pub const THEME: &str = "theme";
    /// Icon mode: "nerd", "unicode" or "ascii". Missing = first run, ask the user.
    pub const ICON_MODE: &str = "icon_mode";
    /// Main screen layout: "split" (Tasks and Events share the height 50/50, the default) or
    /// "fit" (the Events box shrinks to its content).
    pub const LAYOUT: &str = "layout";
    /// First day of the week in the calendar picker: "sunday" (default) or "monday".
    pub const WEEK_START: &str = "week_start";
    /// How times are shown: "12h" (default, "2:00 PM") or "24h" ("14:00").
    pub const TIME_FORMAT: &str = "time_format";
    /// The big "zerohour" title on the main screen: "on" (default) or "off".
    pub const BANNER: &str = "banner";
    /// How the main screen shows notes: "off" (default: one line for the selected item),
    /// "inline" (a preview in each task row) or "detail" (a panel for the selected item).
    pub const NOTES_VIEW: &str = "notes_view";
    /// Whether the Android lists show an item's note under its title: "on" (default) or "off".
    /// Not the same as [`NOTES_VIEW`], which is the terminal app's: that one has three choices
    /// and starts off. Like every setting it stays on this device (settings never sync).
    pub const NOTE_LINE: &str = "note_line";
    /// Reminders master switch: "on" or "off" (default). See `reminders.rs`.
    pub const REMINDERS_ENABLED: &str = "reminders.enabled";
    /// Minutes before a timed task's due time for an extra, earlier reminder: "0" (default,
    /// none) to "1440".
    pub const REMINDERS_LEAD_MINUTES: &str = "reminders.lead_minutes";
    /// Time of day for untimed tasks' reminders and the overdue digest: "HH:MM", default "09:00".
    pub const REMINDERS_DAY_TIME: &str = "reminders.day_time";
    /// The once-a-day overdue digest: "on" or "off" (default).
    pub const REMINDERS_OVERDUE_DIGEST: &str = "reminders.overdue_digest";
}

/// A handle to the open database. All storage goes through this.
///
/// It owns the SQLite `Connection`; when the `Db` is dropped (goes out of scope), Rust closes
/// the connection automatically. No manual cleanup needed — that's ownership at work.
pub struct Db {
    /// `pub(crate)` so the sync bookkeeping in `sync/store.rs` can run its own SQL.
    pub(crate) conn: Connection,
}

impl Db {
    /// Opens (or creates) the database file at `path` and brings its schema up to date.
    ///
    /// Creates the parent folder if needed. Fails with a clear message if the file isn't a
    /// SQLite database or can't be written.
    pub fn open(path: &Path) -> Result<Db> {
        // `if let Some(x) = ...` runs the block only when the Option has a value.
        if let Some(parent) = path.parent() {
            // An empty parent means "current folder", which already exists.
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|e| DbError::Open {
                    path: path.to_path_buf(),
                    reason: format!("couldn't create folder {}: {e}", parent.display()),
                })?;
            }
        }
        let conn = Connection::open(path).map_err(|e| DbError::Open {
            path: path.to_path_buf(),
            reason: e.to_string(),
        })?;
        // SQLite opens files lazily, so a non-database file is only detected on first use.
        // Running the migrations is that first use; we reword the error to name the file.
        Db::init(conn).map_err(|e| match e {
            DbError::Sqlite(inner) => DbError::Open {
                path: path.to_path_buf(),
                reason: inner.to_string(),
            },
            other => other,
        })
    }

    /// Opens a fresh database that lives only in memory. Used by tests and `--demo`.
    pub fn open_in_memory() -> Result<Db> {
        Db::init(Connection::open_in_memory()?)
    }

    /// Shared setup for both constructors: sane settings + migrations.
    fn init(conn: Connection) -> Result<Db> {
        // Wait up to 2s if another process (e.g. a second zerohour window) holds a lock,
        // instead of failing immediately with "database is locked".
        conn.busy_timeout(std::time::Duration::from_secs(2))?;
        let mut db = Db { conn };
        db.migrate()?;
        Ok(db)
    }

    /// Applies any migrations this database hasn't seen yet, each in its own transaction.
    ///
    /// A transaction means "all or nothing": if a migration fails halfway, SQLite rolls back
    /// every statement in it, so the database is never left half-upgraded.
    fn migrate(&mut self) -> Result<()> {
        self.conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS schema_migrations (
                 version    INTEGER PRIMARY KEY,
                 applied_at TEXT NOT NULL
             );",
        )?;
        // The highest version already applied (0 for a brand-new database).
        let current: i64 = self.conn.query_row(
            "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
            [],
            |row| row.get(0),
        )?;

        // `.iter()` walks the list by reference; `.filter(...)` keeps only newer migrations.
        // `&&(v, _)` destructures the reference-to-a-tuple in the closure's argument.
        for (version, sql) in MIGRATIONS.iter().filter(|&&(v, _)| v > current) {
            let tx = self.conn.transaction()?;
            tx.execute_batch(sql)?;
            tx.execute(
                "INSERT INTO schema_migrations (version, applied_at) VALUES (?1, ?2)",
                params![version, ts_to_db(Utc::now())],
            )?;
            tx.commit()?; // Without commit, dropping `tx` would roll everything back.
        }
        Ok(())
    }

    /// The highest schema version applied. Mostly useful for tests and debugging.
    pub fn schema_version(&self) -> Result<i64> {
        Ok(self.conn.query_row(
            "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
            [],
            |row| row.get(0),
        )?)
    }

    // ---- items -------------------------------------------------------------------------

    /// Saves a new item.
    pub fn insert_item(&self, item: &Item) -> Result<()> {
        insert_item_on(&self.conn, item)
    }

    /// Saves changes to an existing item, stamping a fresh `updated_at` (normally `now`; see
    /// [`next_updated_at`] for the clock-skew rule).
    ///
    /// `item: &mut Item` is a *mutable borrow*: we may change the caller's item (to set
    /// `updated_at`), but we don't take ownership of it.
    pub fn update_item(&self, item: &mut Item, now: DateTime<Utc>) -> Result<()> {
        // Base the new timestamp on what's stored, not on the caller's copy: a sync may have
        // updated the row since the caller loaded it.
        let stored = self
            .stored_updated_at(&item.id)?
            .ok_or_else(|| DbError::NotFound(item.id.clone()))?;
        item.updated_at = next_updated_at(stored, now);
        let changed = self.conn.execute(
            "UPDATE items SET kind = ?2, title = ?3, notes = ?4, priority = ?5, date = ?6,
                              repeat = ?7, keep_after_pass = ?8, completed_at = ?9,
                              created_at = ?10, updated_at = ?11, deleted = ?12,
                              due_time = ?13, end_date = ?14,
                              reminders_stopped_for = ?15, location = ?16
             WHERE id = ?1",
            params![
                item.id,
                item.kind.as_str(),
                item.title,
                item.notes,
                item.priority.as_str(),
                item.date.map(date_to_db),
                item.repeat.to_db_string(),
                item.keep_after_pass,
                item.completed_at.map(ts_to_db),
                ts_to_db(item.created_at),
                ts_to_db(item.updated_at),
                item.deleted,
                item.due_time.map(time_to_db),
                item.end_date.map(date_to_db),
                item.reminders_stopped_for.map(date_to_db),
                item.location,
            ],
        )?;
        if changed == 0 {
            return Err(DbError::NotFound(item.id.clone()));
        }
        Ok(())
    }

    /// Soft-deletes an item: marks it deleted (and bumps `updated_at`) but keeps the row,
    /// so the deletion can be synced to other devices later.
    pub fn delete_item(&self, id: &str, now: DateTime<Utc>) -> Result<()> {
        let stored = self
            .stored_updated_at(id)?
            .ok_or_else(|| DbError::NotFound(id.to_string()))?;
        let changed = self.conn.execute(
            "UPDATE items SET deleted = 1, updated_at = ?2 WHERE id = ?1 AND deleted = 0",
            params![id, ts_to_db(next_updated_at(stored, now))],
        )?;
        if changed == 0 {
            return Err(DbError::NotFound(id.to_string()));
        }
        Ok(())
    }

    /// Stops an event's daily reminders for its current range on `today` (local date): the
    /// running one, or the next one if none is running ("skip this year"). Returns that
    /// range's first day, which is what the marker stores.
    ///
    /// Only the marker changes (plus `updated_at`, so the stop syncs). Nothing has to undo it
    /// later: once the range is over, the marker names a past range and no longer matches,
    /// so next year's range is reminded again on its own (see `reminders::reminded_range`).
    ///
    /// Fails with `NotFound` for a missing or deleted id, and with `BadData` for a task or an
    /// event without an end date, which have nothing to stop.
    pub fn stop_event_reminders(
        &self,
        id: &str,
        today: NaiveDate,
        now: DateTime<Utc>,
    ) -> Result<NaiveDate> {
        let mut item = self.live_event(id)?;
        // `ok_or_else` turns `None` (no range) into an error, built only if needed.
        let range = event_range(&item, today)
            .ok_or_else(|| DbError::BadData(format!("event {id} has no end date")))?;
        item.reminders_stopped_for = Some(range.start);
        self.update_item(&mut item, now)?;
        Ok(range.start)
    }

    /// Undoes [`Db::stop_event_reminders`]: the event's daily reminders come back (if its
    /// range is running). Clears the marker whatever range it named.
    pub fn resume_event_reminders(&self, id: &str, now: DateTime<Utc>) -> Result<()> {
        let mut item = self.live_event(id)?;
        item.reminders_stopped_for = None;
        self.update_item(&mut item, now)
    }

    /// Loads an event that isn't deleted, for the stop/resume functions above.
    fn live_event(&self, id: &str) -> Result<Item> {
        // `filter` turns `Some(deleted item)` into `None`, so both cases give `NotFound`.
        let item = self
            .get_item(id)?
            .filter(|item| !item.deleted)
            .ok_or_else(|| DbError::NotFound(id.to_string()))?;
        if item.kind != Kind::Event {
            return Err(DbError::BadData(format!(
                "{id} is a task; only events have daily reminders"
            )));
        }
        Ok(item)
    }

    /// The stored `updated_at` of an item, or `None` if there's no such id.
    fn stored_updated_at(&self, id: &str) -> Result<Option<DateTime<Utc>>> {
        let text: Option<String> = self
            .conn
            .query_row("SELECT updated_at FROM items WHERE id = ?1", [id], |row| {
                row.get(0)
            })
            .optional()?;
        text.as_deref().map(ts_from_db).transpose()
    }

    /// Loads one item by id (including deleted ones), or `None` if there's no such id.
    pub fn get_item(&self, id: &str) -> Result<Option<Item>> {
        get_item_on(&self.conn, id)
    }

    /// Every item that isn't deleted, open and completed, tasks and events.
    pub fn list_items(&self) -> Result<Vec<Item>> {
        let sql = format!("SELECT {ITEM_COLUMNS} FROM items WHERE deleted = 0 ORDER BY created_at");
        let mut stmt = self.conn.prepare(&sql)?;
        // `query_map` runs the query and calls `RawItem::from_row` for each row, lazily.
        let rows = stmt.query_map([], RawItem::from_row)?;
        // Each row is a Result; collect them, stopping at the first error, then convert.
        let mut items = Vec::new();
        for raw in rows {
            items.push(raw?.into_item()?);
        }
        Ok(items)
    }

    // ---- completions -------------------------------------------------------------------

    /// Marks a task done, logs the completion, and — if it repeats — creates the next instance.
    ///
    /// All three writes happen in one transaction, so a crash can't leave a completed task
    /// without its log entry or its next instance. Returns the new instance, if one was made.
    ///
    /// `local_now` is the user's local date and time (for overdue and next-date math, which
    /// work in wall-clock time); `now` is the same moment in UTC, for the stored timestamps.
    pub fn complete_task(
        &mut self,
        id: &str,
        local_now: NaiveDateTime,
        now: DateTime<Utc>,
    ) -> Result<Option<Item>> {
        let mut task = self
            .get_item(id)?
            .filter(|item| !item.deleted && item.kind == Kind::Task)
            // `ok_or_else` turns None into an error (built lazily by the closure).
            .ok_or_else(|| DbError::NotFound(id.to_string()))?;
        if task.is_completed() {
            return Ok(None); // Already done; completing twice would double-count stats.
        }

        // The completion and the next instance get ids *derived* from this task's id (see
        // `model::derived_id`), so completing the same task on two offline devices produces
        // the same rows, which sync then merges into one.
        let completion = Completion {
            id: derived_id(DerivedId::Completion, &task.id),
            item_id: task.id.clone(),
            completed_at: now,
            title_snapshot: task.title.clone(),
            priority_snapshot: task.priority,
            was_overdue: is_overdue(&task, local_now),
        };

        // Build the next instance (if repeating) before we start writing.
        // The next instance keeps the due time (`..task.clone()` below copies it).
        // A series with an end date ("daily until Dec 24") stops there: `.filter` drops a
        // next date past the end, so no instance is made.
        let next = next_instance_date(task.repeat, task.date, task.due_time, local_now)
            .filter(|&date| within_series(&task, date))
            .map(|date| {
                // `..task.clone()` = "every other field copied from the old task".
                Item {
                    id: derived_id(DerivedId::NextInstance, &task.id),
                    date: Some(date),
                    completed_at: None,
                    created_at: now,
                    updated_at: now,
                    ..task.clone()
                }
            });

        task.completed_at = Some(now);
        task.updated_at = next_updated_at(task.updated_at, now);

        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE items SET completed_at = ?2, updated_at = ?3 WHERE id = ?1",
            params![task.id, ts_to_db(now), ts_to_db(task.updated_at)],
        )?;
        // With sync, the other device's copy of these rows may already have arrived (same
        // derived ids). Then we keep what's there instead of failing on a duplicate id.
        if !row_exists_on(&tx, "completions", &completion.id)? {
            insert_completion_on(&tx, &completion)?;
        }
        let next = match next {
            Some(next) if row_exists_on(&tx, "items", &next.id)? => get_item_on(&tx, &next.id)?,
            Some(next) => {
                insert_item_on(&tx, &next)?;
                Some(next)
            }
            None => None,
        };
        tx.commit()?;
        Ok(next)
    }

    // ---- undo (of a Done or a delete, before it has synced) ----------------------------

    /// Undoes a delete made on this device, as long as the deleted version hasn't left it.
    ///
    /// Why only then: sync makes deletes *sticky* (`sync::merge`). Once the server or another
    /// device has the deleted version, clearing the flag here would be deleted again by the
    /// next sync. While the delete is still only local, the server still has the item as it
    /// was, so the restored item simply goes out as an ordinary, newer edit. No new field and
    /// no change to the sync format, so older builds are unaffected.
    ///
    /// Returns [`UndoOutcome::AlreadySynced`] once the deleted version was pushed (or pulled:
    /// another device deleted it), [`UndoOutcome::ChangedSince`] if the item isn't deleted, and
    /// an error for an unknown id. Only an `Undone` changes anything.
    pub fn undo_delete(&self, id: &str, now: DateTime<Utc>) -> Result<UndoOutcome> {
        let item = self
            .get_item(id)?
            .ok_or_else(|| DbError::NotFound(id.to_string()))?;
        if !item.deleted {
            return Ok(UndoOutcome::ChangedSince);
        }
        if item_version_synced(&self.conn, &item)? {
            return Ok(UndoOutcome::AlreadySynced);
        }
        // `next_updated_at` keeps the restored version newer than the deleted one, even if
        // this device's clock went backwards in between.
        self.conn.execute(
            "UPDATE items SET deleted = 0, updated_at = ?2 WHERE id = ?1",
            params![id, ts_to_db(next_updated_at(item.updated_at, now))],
        )?;
        Ok(UndoOutcome::Undone)
    }

    /// Undoes [`Db::complete_task`] on this device, as long as nothing it wrote has left it:
    /// reopens the task, removes its completion log entry (so stats are exactly as before),
    /// and removes the next instance a repeating task got.
    ///
    /// Why only before a sync: completion is sticky in `sync::merge`, and completion entries
    /// are add-only on the server, so a completion another device has seen can't be taken
    /// back. Before that, the completion entry and the next instance exist only in this
    /// database, so deleting their rows outright is safe: no other copy can bring them back.
    ///
    /// Refused ([`UndoOutcome::AlreadySynced`]) if the completed task, its completion entry or
    /// its next instance is known to sync (pushed, or pulled from another device that completed
    /// the same task: they share derived ids). Refused ([`UndoOutcome::ChangedSince`]) if the
    /// task isn't completed or the next instance was edited, completed or deleted since. All
    /// writes happen in one transaction, so an undo is never half done.
    pub fn undo_complete(&mut self, id: &str, now: DateTime<Utc>) -> Result<UndoOutcome> {
        let task = self
            .get_item(id)?
            .filter(|item| item.kind == Kind::Task)
            .ok_or_else(|| DbError::NotFound(id.to_string()))?;
        if task.deleted || !task.is_completed() {
            return Ok(UndoOutcome::ChangedSince);
        }
        // The rows `complete_task` wrote have ids derived from the task's id.
        let completion_id = derived_id(DerivedId::Completion, &task.id);
        let next_id = derived_id(DerivedId::NextInstance, &task.id);
        let next = self.get_item(&next_id)?;

        // Anything sync already knows about can't be taken back.
        let next_known = match &next {
            Some(_) => doc_known(&self.conn, &format!("item:{next_id}"))?,
            None => false,
        };
        if item_version_synced(&self.conn, &task)?
            || doc_known(&self.conn, &format!("completion:{completion_id}"))?
            || next_known
        {
            return Ok(UndoOutcome::AlreadySynced);
        }
        // No log entry under the derived id: completed some other way (an old build's random
        // id), so we can't tell which entry to remove.
        if !row_exists_on(&self.conn, "completions", &completion_id)? {
            return Ok(UndoOutcome::ChangedSince);
        }
        // The next instance must be exactly as `complete_task` made it: any edit bumps
        // `updated_at` past `created_at`, and removing it would throw that edit away.
        if let Some(next) = &next {
            let untouched =
                !next.deleted && next.completed_at.is_none() && next.updated_at == next.created_at;
            if !untouched {
                return Ok(UndoOutcome::ChangedSince);
            }
        }

        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE items SET completed_at = NULL, updated_at = ?2 WHERE id = ?1",
            params![task.id, ts_to_db(next_updated_at(task.updated_at, now))],
        )?;
        tx.execute("DELETE FROM completions WHERE id = ?1", [&completion_id])?;
        if next.is_some() {
            tx.execute("DELETE FROM items WHERE id = ?1", [&next_id])?;
        }
        tx.commit()?;
        Ok(UndoOutcome::Undone)
    }

    /// Adds a completion log entry directly. Used by the demo data seeder and tests;
    /// normal completions go through [`Db::complete_task`].
    pub fn insert_completion(&self, completion: &Completion) -> Result<()> {
        insert_completion_on(&self.conn, completion)
    }

    /// The whole completion log, oldest first. This is the input for `stats::compute`.
    pub fn list_completions(&self) -> Result<Vec<Completion>> {
        completions_where(&self.conn, "1 = 1")
    }

    // ---- reminders sent (desktop `zerohour remind`) ------------------------------------

    /// True if the reminder with this key (see `reminders::Reminder::key`) was already shown
    /// on this device.
    pub fn reminder_was_sent(&self, key: &str) -> Result<bool> {
        // `.optional()` turns "no rows" into `Ok(None)` instead of an error.
        let found: Option<i64> = self
            .conn
            .query_row(
                "SELECT 1 FROM reminders_sent WHERE key = ?1",
                [key],
                |row| row.get(0),
            )
            .optional()?;
        Ok(found.is_some())
    }

    /// Remembers that a reminder was shown. Call this only *after* a successful send, so a
    /// failed one is tried again on the next run.
    ///
    /// `fire_at` is the reminder's local wall-clock time (used for pruning); `sent_at` is the
    /// moment it was shown, in UTC. Recording the same key twice is harmless: the first row is
    /// kept ("ON CONFLICT DO NOTHING").
    pub fn record_reminder_sent(
        &self,
        key: &str,
        fire_at: NaiveDateTime,
        sent_at: DateTime<Utc>,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO reminders_sent (key, fire_at, sent_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(key) DO NOTHING",
            params![key, minute_to_db(fire_at), ts_to_db(sent_at)],
        )?;
        Ok(())
    }

    /// Forgets the reminders whose time is before `before` (local wall-clock time), and
    /// returns how many were removed. Keeps the table small: a reminder that old can never be
    /// planned again by `zerohour remind`, whose window only looks a few minutes back.
    pub fn prune_reminders_sent(&self, before: NaiveDateTime) -> Result<usize> {
        // `fire_at` is always written by `minute_to_db` (same width, biggest unit first), so
        // comparing the texts gives the same answer as comparing the times.
        Ok(self.conn.execute(
            "DELETE FROM reminders_sent WHERE fire_at < ?1",
            [minute_to_db(before)],
        )?)
    }

    // ---- settings ----------------------------------------------------------------------

    /// Reads a setting, or `None` if it was never set.
    pub fn get_setting(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |row| {
                row.get(0)
            })
            .optional()?)
    }

    /// Writes a setting, replacing any previous value ("upsert").
    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }
}

/// The default database location: the platform's data folder, e.g.
/// `~/.local/share/zerohour/zerohour.db` on Linux.
///
/// Returns `None` if the OS doesn't tell us a home folder (rare; then use `--db`).
pub fn default_db_path() -> Option<PathBuf> {
    // ProjectDirs::from(qualifier, organization, application). We only need the app name.
    directories::ProjectDirs::from("", "", crate::APP_NAME)
        .map(|dirs| dirs.data_dir().join(format!("{}.db", crate::APP_NAME)))
}

// ---- helpers ---------------------------------------------------------------------------
//
// These take `&Connection` so they work both on the plain connection and inside a
// transaction: a rusqlite `Transaction` "derefs" to a `Connection`, meaning `&tx` can be
// passed wherever `&Connection` is expected.

/// Loads completions matching an SQL condition (`filter`), oldest first.
///
/// `filter` is always a constant written in this crate (e.g. `"1 = 1"` for "all rows"), never
/// user input, so pasting it into the SQL is safe.
pub(crate) fn completions_where(conn: &Connection, filter: &str) -> Result<Vec<Completion>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT id, item_id, completed_at, title_snapshot, priority_snapshot, was_overdue
         FROM completions WHERE {filter} ORDER BY completed_at"
    ))?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, String>(4)?,
            row.get::<_, bool>(5)?,
        ))
    })?;
    let mut out = Vec::new();
    for row in rows {
        let (id, item_id, completed_at, title, priority, was_overdue) = row?;
        out.push(Completion {
            id,
            item_id,
            completed_at: ts_from_db(&completed_at)?,
            title_snapshot: title,
            priority_snapshot: Priority::parse(&priority)
                .ok_or_else(|| DbError::BadData(format!("unknown priority '{priority}'")))?,
            was_overdue,
        });
    }
    Ok(out)
}

/// Loads one item by id using the given connection or transaction.
pub(crate) fn get_item_on(conn: &Connection, id: &str) -> Result<Option<Item>> {
    let sql = format!("SELECT {ITEM_COLUMNS} FROM items WHERE id = ?1");
    // `.optional()` turns "no rows" into `Ok(None)` instead of an error.
    let raw = conn.query_row(&sql, [id], RawItem::from_row).optional()?;
    // `.map(...)` converts the inner RawItem if present; `.transpose()` flips
    // `Option<Result<Item>>` into `Result<Option<Item>>` so `?` can be used on it.
    raw.map(RawItem::into_item).transpose()
}

/// Inserts an item row using the given connection or transaction.
pub(crate) fn insert_item_on(conn: &Connection, item: &Item) -> Result<()> {
    write_item_on(conn, item, "INSERT")
}

/// Inserts an item row, or overwrites the row with the same id. Used when sync brings in a
/// newer version of an item.
#[cfg(feature = "sync")]
pub(crate) fn replace_item_on(conn: &Connection, item: &Item) -> Result<()> {
    write_item_on(conn, item, "INSERT OR REPLACE")
}

/// Shared body of [`insert_item_on`] and `replace_item_on`: `verb` is the SQL that starts the
/// statement (a constant, never user input).
fn write_item_on(conn: &Connection, item: &Item, verb: &str) -> Result<()> {
    conn.execute(
        &format!(
            "{verb} INTO items ({ITEM_COLUMNS})
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15,
                     ?16)"
        ),
        params![
            item.id,
            item.kind.as_str(),
            item.title,
            item.notes,
            item.priority.as_str(),
            item.date.map(date_to_db),
            item.repeat.to_db_string(),
            item.keep_after_pass,
            item.completed_at.map(ts_to_db),
            ts_to_db(item.created_at),
            ts_to_db(item.updated_at),
            item.deleted,
            item.due_time.map(time_to_db),
            item.end_date.map(date_to_db),
            item.reminders_stopped_for.map(date_to_db),
            item.location,
        ],
    )?;
    Ok(())
}

/// True if `table` has a row with this `id`. `table` is always one of our own constant names,
/// never user input, so building the SQL with `format!` is safe here.
pub(crate) fn row_exists_on(conn: &Connection, table: &str, id: &str) -> Result<bool> {
    let found = conn
        .query_row(
            &format!("SELECT 1 FROM {table} WHERE id = ?1"),
            [id],
            |_| Ok(()),
        )
        .optional()?;
    Ok(found.is_some())
}

/// True if sync's bookkeeping knows this document (`item:<id>` or `completion:<id>`): this
/// device pushed it, or pulled it from the server.
///
/// The `sync_docs` table exists in every database (migration 2), with or without the `sync`
/// feature, so this also works in local-only builds: there it is simply empty, unless the
/// file was synced by a build with sync.
fn doc_known(conn: &Connection, doc_id: &str) -> Result<bool> {
    let found = conn
        .query_row(
            "SELECT 1 FROM sync_docs WHERE doc_id = ?1",
            [doc_id],
            |_| Ok(()),
        )
        .optional()?;
    Ok(found.is_some())
}

/// True if the version of `item` stored now is the one sync last pushed or pulled, i.e. the
/// server already has exactly this version. (Sync records that version's `updated_at` in
/// `sync_docs.synced_updated_at`; a later local change makes the two differ.)
fn item_version_synced(conn: &Connection, item: &Item) -> Result<bool> {
    // Two layers of `Option`: the outer one is "is there a row", the inner one "is the
    // column NULL" (it is for a version that was never pushed).
    let synced: Option<Option<String>> = conn
        .query_row(
            "SELECT synced_updated_at FROM sync_docs WHERE doc_id = ?1",
            [format!("item:{}", item.id)],
            |row| row.get(0),
        )
        .optional()?;
    // `matches!` with a guard (`if ...`): a row whose time is this version's time.
    Ok(matches!(synced, Some(Some(text)) if text == ts_to_db(item.updated_at)))
}

/// Inserts a completion row using the given connection or transaction.
pub(crate) fn insert_completion_on(conn: &Connection, c: &Completion) -> Result<()> {
    conn.execute(
        "INSERT INTO completions
             (id, item_id, completed_at, title_snapshot, priority_snapshot, was_overdue)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            c.id,
            c.item_id,
            ts_to_db(c.completed_at),
            c.title_snapshot,
            c.priority_snapshot.as_str(),
            c.was_overdue,
        ],
    )?;
    Ok(())
}

/// An item row exactly as stored (all text), before we parse it into a real [`Item`].
///
/// Reading happens in two steps because rusqlite's row callback can only return rusqlite
/// errors; parsing our own formats (dates, enums) happens afterwards with our own errors.
pub(crate) struct RawItem {
    id: String,
    kind: String,
    title: String,
    notes: Option<String>,
    priority: String,
    date: Option<String>,
    repeat: String,
    keep_after_pass: bool,
    completed_at: Option<String>,
    created_at: String,
    updated_at: String,
    deleted: bool,
    due_time: Option<String>,
    end_date: Option<String>,
    reminders_stopped_for: Option<String>,
    location: Option<String>,
}

impl RawItem {
    /// Reads the columns listed in [`ITEM_COLUMNS`], in order.
    ///
    /// `Row<'_>` has a *lifetime* parameter: the row borrows from the running query and is only
    /// valid while it runs. `'_` tells Rust "work out that lifetime yourself".
    pub(crate) fn from_row(row: &Row<'_>) -> rusqlite::Result<RawItem> {
        Ok(RawItem {
            id: row.get(0)?,
            kind: row.get(1)?,
            title: row.get(2)?,
            notes: row.get(3)?,
            priority: row.get(4)?,
            date: row.get(5)?,
            repeat: row.get(6)?,
            keep_after_pass: row.get(7)?,
            completed_at: row.get(8)?,
            created_at: row.get(9)?,
            updated_at: row.get(10)?,
            deleted: row.get(11)?,
            due_time: row.get(12)?,
            end_date: row.get(13)?,
            reminders_stopped_for: row.get(14)?,
            location: row.get(15)?,
        })
    }

    /// Parses the text columns into proper types, failing with a clear message on bad data.
    pub(crate) fn into_item(self) -> Result<Item> {
        let bad = |what: &str, value: &str| DbError::BadData(format!("unknown {what} '{value}'"));
        Ok(Item {
            kind: Kind::parse(&self.kind).ok_or_else(|| bad("kind", &self.kind))?,
            priority: Priority::parse(&self.priority)
                .ok_or_else(|| bad("priority", &self.priority))?,
            repeat: RepeatRule::parse(&self.repeat).ok_or_else(|| bad("repeat", &self.repeat))?,
            date: self.date.as_deref().map(date_from_db).transpose()?,
            due_time: self.due_time.as_deref().map(time_from_db).transpose()?,
            completed_at: self.completed_at.as_deref().map(ts_from_db).transpose()?,
            created_at: ts_from_db(&self.created_at)?,
            updated_at: ts_from_db(&self.updated_at)?,
            id: self.id,
            title: self.title,
            notes: self.notes,
            location: self.location,
            keep_after_pass: self.keep_after_pass,
            deleted: self.deleted,
            // `Option<&str>` → `Option<Result<NaiveDate>>` → `Result<Option<NaiveDate>>`:
            // `transpose` swaps the two wrappers so `?` can catch a malformed date.
            end_date: self.end_date.as_deref().map(date_from_db).transpose()?,
            reminders_stopped_for: self
                .reminders_stopped_for
                .as_deref()
                .map(date_from_db)
                .transpose()?,
        })
    }
}

/// Date -> `"2026-12-25"`.
pub(crate) fn date_to_db(date: NaiveDate) -> String {
    date.format("%Y-%m-%d").to_string()
}

/// `"2026-12-25"` -> Date.
pub(crate) fn date_from_db(s: &str) -> Result<NaiveDate> {
    NaiveDate::parse_from_str(s, "%Y-%m-%d")
        .map_err(|_| DbError::BadData(format!("bad date '{s}'")))
}

/// Time of day -> `"14:00"` (local wall-clock time, 24-hour).
pub(crate) fn time_to_db(time: NaiveTime) -> String {
    time.format("%H:%M").to_string()
}

/// `"14:00"` -> time of day.
pub(crate) fn time_from_db(s: &str) -> Result<NaiveTime> {
    NaiveTime::parse_from_str(s, "%H:%M").map_err(|_| DbError::BadData(format!("bad time '{s}'")))
}

/// Local date and time, to the minute -> `"2026-10-26T14:00"` (the same form as the time in a
/// reminder's key).
pub(crate) fn minute_to_db(at: NaiveDateTime) -> String {
    at.format("%Y-%m-%dT%H:%M").to_string()
}

/// Timestamp -> `"2026-10-08T14:03:00.123Z"` (RFC 3339, always UTC, always the same width
/// so that text sorting equals time sorting).
pub(crate) fn ts_to_db(ts: DateTime<Utc>) -> String {
    ts.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

/// RFC 3339 text -> UTC timestamp.
pub(crate) fn ts_from_db(s: &str) -> Result<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s)
        .map(|ts| ts.with_timezone(&Utc))
        .map_err(|_| DbError::BadData(format!("bad timestamp '{s}'")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Unit, new_id};
    use chrono::TimeZone;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    /// Midday on a date, as the local date-time `complete_task` takes.
    fn noon(date: NaiveDate) -> NaiveDateTime {
        date.and_hms_opt(12, 0, 0).unwrap()
    }

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 10, 8, 12, 0, 0).unwrap()
    }

    #[test]
    fn migrations_run_once_and_set_version() {
        let mut db = Db::open_in_memory().unwrap();
        assert_eq!(db.schema_version().unwrap(), 7);
        // Running again must be a no-op (no "table already exists" error).
        db.migrate().unwrap();
        assert_eq!(db.schema_version().unwrap(), 7);
    }

    #[test]
    fn version_1_database_upgrades_without_touching_existing_rows() {
        // Build a database exactly as a phase 1 build left it: only migration 1 applied.
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL);",
        )
        .unwrap();
        conn.execute_batch(MIGRATIONS[0].1).unwrap();
        conn.execute(
            "INSERT INTO schema_migrations (version, applied_at) VALUES (1, ?1)",
            [ts_to_db(now())],
        )
        .unwrap();
        let old = Db { conn };
        let mut task = Item::new(Kind::Task, "old task", now());
        task.date = Some(d(2026, 10, 1));
        // Written with the version-1 column list, as a phase 1 build would have.
        old.conn
            .execute(
                "INSERT INTO items (id, kind, title, notes, priority, date, repeat,
                                    keep_after_pass, completed_at, created_at, updated_at, deleted)
                 VALUES (?1, 'task', 'old task', NULL, 'medium', '2026-10-01', 'none', 0, NULL,
                         ?2, ?2, 0)",
                params![task.id, ts_to_db(now())],
            )
            .unwrap();
        // The completion and the next instance get ids *derived* from this task's id (see
        // `model::derived_id`), so completing the same task on two offline devices produces
        // the same rows, which sync then merges into one.
        let completion = Completion {
            id: derived_id(DerivedId::Completion, &task.id),
            item_id: task.id.clone(),
            completed_at: now(),
            title_snapshot: "old task".into(),
            priority_snapshot: Priority::Medium,
            was_overdue: true,
        };
        old.insert_completion(&completion).unwrap();
        old.set_setting(settings_keys::THEME, "Nord").unwrap();

        // Re-run initialization the way `Db::open` does on the next start.
        let db = Db::init(old.conn).unwrap();
        assert_eq!(db.schema_version().unwrap(), 7);
        assert_eq!(db.list_items().unwrap(), vec![task]);
        assert_eq!(db.list_completions().unwrap(), vec![completion]);
        assert_eq!(
            db.get_setting(settings_keys::THEME).unwrap().as_deref(),
            Some("Nord")
        );
        // The new table exists and starts empty.
        let rows: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM sync_docs", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rows, 0);
    }

    #[test]
    fn version_2_database_upgrades_with_no_due_times() {
        // A database as the sync build left it: migrations 1 and 2 applied.
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL);",
        )
        .unwrap();
        for (version, sql) in &MIGRATIONS[..2] {
            conn.execute_batch(sql).unwrap();
            conn.execute(
                "INSERT INTO schema_migrations (version, applied_at) VALUES (?1, ?2)",
                params![version, ts_to_db(now())],
            )
            .unwrap();
        }
        // An event written with the old column list (no due_time column existed).
        conn.execute(
            "INSERT INTO items (id, kind, title, notes, priority, date, repeat, keep_after_pass,
                                completed_at, created_at, updated_at, deleted)
             VALUES ('e1', 'event', 'Christmas', NULL, 'medium', '2026-12-25', 'yearly', 0,
                     NULL, '2026-10-01T00:00:00.000Z', '2026-10-01T00:00:00.000Z', 0)",
            [],
        )
        .unwrap();

        let db = Db::init(conn).unwrap();
        assert_eq!(db.schema_version().unwrap(), 7);
        let christmas = db.get_item("e1").unwrap().unwrap();
        assert_eq!(christmas.title, "Christmas");
        assert_eq!(christmas.date, Some(d(2026, 12, 25)));
        assert_eq!(christmas.repeat, RepeatRule::Yearly);
        assert_eq!(christmas.due_time, None, "existing rows get no time");
    }

    /// A database exactly as a schema-3 build leaves it, with one task, one completion, a
    /// setting and a sync bookkeeping row in it.
    fn version_3_database() -> (Connection, Item, Completion) {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL);",
        )
        .unwrap();
        for (version, sql) in &MIGRATIONS[..3] {
            conn.execute_batch(sql).unwrap();
            conn.execute(
                "INSERT INTO schema_migrations (version, applied_at) VALUES (?1, ?2)",
                params![version, ts_to_db(now())],
            )
            .unwrap();
        }
        let old = Db { conn };
        let mut task = Item::new(Kind::Task, "Fill Out Your Timesheet", now());
        task.date = Some(d(2026, 10, 26));
        task.due_time = NaiveTime::from_hms_opt(14, 0, 0);
        // Written with the schema-3 column list, as a schema-3 build would have (today's
        // `insert_item` names columns that don't exist yet in this database).
        old.conn
            .execute(
                "INSERT INTO items (id, kind, title, notes, priority, date, repeat,
                                    keep_after_pass, completed_at, created_at, updated_at,
                                    deleted, due_time)
                 VALUES (?1, 'task', ?2, NULL, 'medium', '2026-10-26', 'none', 0, NULL,
                         ?3, ?3, 0, '14:00')",
                params![task.id, task.title, ts_to_db(now())],
            )
            .unwrap();
        let completion = Completion {
            id: new_id(),
            item_id: task.id.clone(),
            completed_at: now(),
            title_snapshot: task.title.clone(),
            priority_snapshot: task.priority,
            was_overdue: false,
        };
        old.insert_completion(&completion).unwrap();
        old.set_setting(settings_keys::REMINDERS_ENABLED, "on")
            .unwrap();
        old.conn
            .execute(
                "INSERT INTO sync_docs (doc_id, rev, synced_updated_at) VALUES ('item:x', '1-a', NULL)",
                [],
            )
            .unwrap();
        (old.conn, task, completion)
    }

    #[test]
    fn version_3_database_upgrades_adding_only_the_reminder_log_and_columns() {
        let (conn, task, completion) = version_3_database();
        let db = Db::init(conn).unwrap();
        assert_eq!(db.schema_version().unwrap(), 7);
        // Every existing row is untouched.
        assert_eq!(db.list_items().unwrap(), vec![task]);
        assert_eq!(db.list_completions().unwrap(), vec![completion]);
        assert_eq!(
            db.get_setting(settings_keys::REMINDERS_ENABLED)
                .unwrap()
                .as_deref(),
            Some("on")
        );
        let count = |table: &str| -> i64 {
            db.conn
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
                .unwrap()
        };
        assert_eq!(count("sync_docs"), 1);
        // The new table exists and starts empty.
        assert_eq!(count("reminders_sent"), 0);
        // Exactly one table was added: the six user tables (with schema_migrations).
        let tables: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(tables, 6);
    }

    /// A database exactly as the earlier test build left it: migrations 1 to 5 applied, so
    /// it has the unused `remind_days_before` column (here even with a stray value in it).
    fn version_5_database() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL);",
        )
        .unwrap();
        for (version, sql) in &MIGRATIONS[..5] {
            conn.execute_batch(sql).unwrap();
            conn.execute(
                "INSERT INTO schema_migrations (version, applied_at) VALUES (?1, ?2)",
                params![version, ts_to_db(now())],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO items (id, kind, title, notes, priority, date, repeat, keep_after_pass,
                                completed_at, created_at, updated_at, deleted, due_time,
                                remind_days_before, reminders_stopped_for)
             VALUES ('e1', 'event', 'Advent of Cyber', 'one room a day', 'medium',
                     '2026-12-01', 'yearly', 0, NULL, '2026-10-01T00:00:00.000Z',
                     '2026-10-01T00:00:00.000Z', 0, NULL, 23, NULL)",
            [],
        )
        .unwrap();
        conn
    }

    #[test]
    fn version_5_database_upgrades_with_no_end_dates() {
        let db = Db::init(version_5_database()).unwrap();
        assert_eq!(db.schema_version().unwrap(), 7);
        let event = db.get_item("e1").unwrap().unwrap();
        // Every old field is untouched...
        assert_eq!(event.title, "Advent of Cyber");
        assert_eq!(event.notes.as_deref(), Some("one room a day"));
        assert_eq!(event.date, Some(d(2026, 12, 1)));
        assert_eq!(event.repeat, RepeatRule::Yearly);
        assert_eq!(ts_to_db(event.updated_at), "2026-10-01T00:00:00.000Z");
        // ...the new one starts empty, and the old window (23) is simply not read.
        assert_eq!(event.end_date, None);
        assert_eq!(event.reminders_stopped_for, None);
    }

    /// A database exactly as the release before locations left it: migrations 1 to 6, with an
    /// event that uses everything that release knew, a sync row and a setting.
    fn version_6_database() -> Connection {
        let conn = version_5_database();
        // Continue from the version 5 database: run migration 6 the way that build did.
        let (version, sql) = MIGRATIONS[5];
        conn.execute_batch(sql).unwrap();
        conn.execute(
            "INSERT INTO schema_migrations (version, applied_at) VALUES (?1, ?2)",
            params![version, ts_to_db(now())],
        )
        .unwrap();
        conn.execute_batch(
            "UPDATE items SET end_date = '2026-12-24', reminders_stopped_for = '2026-12-01';
             INSERT INTO sync_docs VALUES ('item:e1', '3-abc', '2026-10-01T00:00:00.000Z');
             INSERT INTO settings VALUES ('theme', 'Nord');",
        )
        .unwrap();
        conn
    }

    #[test]
    fn version_6_database_upgrades_to_7_with_no_locations() {
        let conn = version_6_database();
        // Everything stored before the upgrade, column by column, as text.
        let dump = |conn: &Connection| -> String {
            conn.query_row(
                "SELECT id || kind || title || notes || priority || date || repeat ||
                        created_at || updated_at || deleted || end_date || reminders_stopped_for
                 FROM items",
                [],
                |r| r.get(0),
            )
            .unwrap()
        };
        let before = dump(&conn);
        let mut db = Db::init(conn).unwrap();
        assert_eq!(db.schema_version().unwrap(), 7);
        // No old value changed, and the new field starts empty.
        assert_eq!(dump(&db.conn), before);
        let event = db.get_item("e1").unwrap().unwrap();
        assert_eq!(event.location, None);
        assert_eq!(event.end_date, Some(d(2026, 12, 24)));
        // The upgrade isn't an edit: the item still counts as synced, so it isn't pushed.
        assert!(item_version_synced(&db.conn, &event).unwrap());
        assert_eq!(db.get_setting("theme").unwrap().as_deref(), Some("Nord"));
        // Opening it again runs nothing twice (adding the same column again would fail).
        db.migrate().unwrap();
        assert_eq!(db.schema_version().unwrap(), 7);
    }

    #[test]
    fn location_round_trips_and_carries_to_the_next_instance() {
        let mut db = Db::open_in_memory().unwrap();
        let mut task = Item::new(Kind::Task, "Physio", now());
        task.date = Some(d(2026, 10, 8));
        task.repeat = RepeatRule::Weekly;
        task.location = Some("Elm St office".into());
        db.insert_item(&task).unwrap();
        assert_eq!(db.get_item(&task.id).unwrap().unwrap(), task);

        // An edit can change it...
        task.location = Some("Oak Ave office".into());
        db.update_item(&mut task, now()).unwrap();
        assert_eq!(db.get_item(&task.id).unwrap().unwrap(), task);
        // ...the next instance of a repeating task is at the same place...
        let next = db
            .complete_task(&task.id, noon(d(2026, 10, 8)), now())
            .unwrap()
            .unwrap();
        assert_eq!(next.location.as_deref(), Some("Oak Ave office"));
        // ...and clearing it stores "no location" again.
        let mut next = db.get_item(&next.id).unwrap().unwrap();
        next.location = None;
        db.update_item(&mut next, now()).unwrap();
        assert_eq!(db.get_item(&next.id).unwrap().unwrap().location, None);
    }

    #[test]
    fn writing_an_item_leaves_the_unused_column_alone() {
        let db = Db::init(version_5_database()).unwrap();
        let mut event = db.get_item("e1").unwrap().unwrap();
        event.end_date = Some(d(2026, 12, 24));
        db.update_item(&mut event, now()).unwrap();
        let old_window: Option<i64> = db
            .conn
            .query_row(
                "SELECT remind_days_before FROM items WHERE id = 'e1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        // Untouched (no statement names the column), and harmless.
        assert_eq!(old_window, Some(23));
    }

    #[test]
    fn end_date_and_stop_round_trip() {
        let db = Db::open_in_memory().unwrap();
        let mut event = Item::new(Kind::Event, "Advent of Cyber", now());
        event.date = Some(d(2026, 12, 1));
        event.repeat = RepeatRule::Yearly;
        event.end_date = Some(d(2026, 12, 24));
        event.reminders_stopped_for = Some(d(2026, 12, 1));
        db.insert_item(&event).unwrap();
        assert_eq!(db.get_item(&event.id).unwrap().unwrap(), event);

        // An edit can change and clear them.
        event.end_date = None;
        event.reminders_stopped_for = None;
        db.update_item(&mut event, now() + chrono::TimeDelta::minutes(1))
            .unwrap();
        assert_eq!(db.get_item(&event.id).unwrap().unwrap(), event);
    }

    #[test]
    fn stopping_marks_the_current_range_and_resuming_clears_it() {
        let db = Db::open_in_memory().unwrap();
        let mut event = Item::new(Kind::Event, "Advent of Cyber", now());
        // Stored with last year's dates: a yearly range moves to this year's.
        event.date = Some(d(2025, 12, 1));
        event.end_date = Some(d(2025, 12, 24));
        event.repeat = RepeatRule::Yearly;
        db.insert_item(&event).unwrap();

        let later = now() + chrono::TimeDelta::hours(1);
        let stopped = db
            .stop_event_reminders(&event.id, d(2026, 12, 5), later)
            .unwrap();
        assert_eq!(stopped, d(2026, 12, 1));
        let saved = db.get_item(&event.id).unwrap().unwrap();
        assert_eq!(saved.reminders_stopped_for, Some(d(2026, 12, 1)));
        assert_eq!(saved.updated_at, later, "bumped, so the stop syncs");
        // Everything else is untouched.
        assert_eq!((saved.date, saved.end_date), (event.date, event.end_date));

        // Before the range starts, a stop names the coming range ("skip this year").
        let skipped = db
            .stop_event_reminders(&event.id, d(2027, 11, 20), later)
            .unwrap();
        assert_eq!(skipped, d(2027, 12, 1));

        db.resume_event_reminders(&event.id, later + chrono::TimeDelta::hours(1))
            .unwrap();
        assert_eq!(
            db.get_item(&event.id)
                .unwrap()
                .unwrap()
                .reminders_stopped_for,
            None
        );
    }

    #[test]
    fn only_live_events_with_an_end_date_can_be_stopped() {
        let db = Db::open_in_memory().unwrap();
        let today = d(2026, 12, 10);
        let task = Item::new(Kind::Task, "A task", now());
        db.insert_item(&task).unwrap();
        assert!(matches!(
            db.stop_event_reminders(&task.id, today, now()),
            Err(DbError::BadData(_))
        ));
        let mut no_end = Item::new(Kind::Event, "No end date", now());
        no_end.date = Some(d(2026, 12, 24));
        db.insert_item(&no_end).unwrap();
        assert!(matches!(
            db.stop_event_reminders(&no_end.id, today, now()),
            Err(DbError::BadData(_))
        ));
        let mut gone = Item::new(Kind::Event, "Gone", now());
        gone.date = Some(d(2026, 12, 1));
        gone.end_date = Some(d(2026, 12, 24));
        db.insert_item(&gone).unwrap();
        db.delete_item(&gone.id, now()).unwrap();
        assert!(matches!(
            db.stop_event_reminders(&gone.id, today, now()),
            Err(DbError::NotFound(_))
        ));
        assert!(matches!(
            db.resume_event_reminders("no-such-id", now()),
            Err(DbError::NotFound(_))
        ));
    }

    #[test]
    fn a_repeating_task_makes_no_instance_past_its_until_date() {
        let mut db = Db::open_in_memory().unwrap();
        let mut room = Item::new(Kind::Task, "Advent of Cyber room", now());
        room.date = Some(d(2026, 12, 23));
        room.repeat = RepeatRule::Daily;
        room.end_date = Some(d(2026, 12, 24));
        db.insert_item(&room).unwrap();

        // Done on Dec 23: the Dec 24 instance comes, and keeps the end date.
        let at = |day: u32| d(2026, 12, day).and_hms_opt(20, 0, 0).unwrap();
        let next = db.complete_task(&room.id, at(23), now()).unwrap().unwrap();
        assert_eq!(next.date, Some(d(2026, 12, 24)));
        assert_eq!(next.end_date, Some(d(2026, 12, 24)));
        // Done on Dec 24: the series is over.
        assert_eq!(db.complete_task(&next.id, at(24), now()).unwrap(), None);

        // An instance done late, after the end date, makes none either.
        let mut late = room.clone();
        late.id = new_id();
        late.date = Some(d(2026, 12, 20));
        db.insert_item(&late).unwrap();
        assert_eq!(db.complete_task(&late.id, at(26), now()).unwrap(), None);
    }

    /// 2026-10-26 at `h:m`, local wall-clock time.
    fn oct26(h: u32, m: u32) -> NaiveDateTime {
        d(2026, 10, 26).and_hms_opt(h, m, 0).unwrap()
    }

    #[test]
    fn a_recorded_reminder_is_remembered_and_recording_twice_is_harmless() {
        let db = Db::open_in_memory().unwrap();
        let key = "abc|Due|2026-10-26T14:00";
        assert!(!db.reminder_was_sent(key).unwrap());
        db.record_reminder_sent(key, oct26(14, 0), now()).unwrap();
        assert!(db.reminder_was_sent(key).unwrap());
        db.record_reminder_sent(key, oct26(14, 0), now()).unwrap();
        // Another key is still unsent.
        assert!(!db.reminder_was_sent("abc|Lead|2026-10-26T13:45").unwrap());
        let fire_at: String = db
            .conn
            .query_row(
                "SELECT fire_at FROM reminders_sent WHERE key = ?1",
                [key],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(fire_at, "2026-10-26T14:00");
    }

    #[test]
    fn pruning_removes_only_reminders_before_the_cutoff() {
        let db = Db::open_in_memory().unwrap();
        db.record_reminder_sent("old", oct26(9, 0), now()).unwrap();
        db.record_reminder_sent("edge", oct26(14, 0), now())
            .unwrap();
        db.record_reminder_sent("new", oct26(15, 0), now()).unwrap();
        assert_eq!(db.prune_reminders_sent(oct26(14, 0)).unwrap(), 1);
        assert!(!db.reminder_was_sent("old").unwrap());
        assert!(db.reminder_was_sent("edge").unwrap());
        assert!(db.reminder_was_sent("new").unwrap());
    }

    #[test]
    fn due_time_round_trips_and_carries_to_the_next_instance() {
        let mut db = Db::open_in_memory().unwrap();
        let mut task = Item::new(Kind::Task, "standup", now());
        task.date = Some(d(2026, 10, 8));
        task.due_time = NaiveTime::from_hms_opt(14, 0, 0);
        task.repeat = RepeatRule::Daily;
        db.insert_item(&task).unwrap();
        assert_eq!(db.get_item(&task.id).unwrap().unwrap(), task);

        // Due yesterday at 2 PM, done today at 10 AM: late (so logged as overdue), and today's
        // 2 PM is still ahead, so the next one is due today at 2 PM.
        let ten_am = d(2026, 10, 9).and_hms_opt(10, 0, 0).unwrap();
        let next = db.complete_task(&task.id, ten_am, now()).unwrap().unwrap();
        assert_eq!(next.date, Some(d(2026, 10, 9)));
        assert_eq!(next.due_time, task.due_time);
        assert!(db.list_completions().unwrap()[0].was_overdue);

        // Editing can remove the time again.
        let mut edited = db.get_item(&next.id).unwrap().unwrap();
        edited.due_time = None;
        db.update_item(&mut edited, now()).unwrap();
        assert_eq!(db.get_item(&next.id).unwrap().unwrap().due_time, None);
    }

    #[test]
    fn insert_get_update_round_trip() {
        let db = Db::open_in_memory().unwrap();
        let mut item = Item::new(Kind::Event, "Christmas", now());
        item.date = Some(d(2026, 12, 25));
        item.repeat = RepeatRule::Yearly;
        item.notes = Some("buy gifts".into());
        item.keep_after_pass = true;
        db.insert_item(&item).unwrap();

        let loaded = db.get_item(&item.id).unwrap().unwrap();
        assert_eq!(loaded, item);

        let later = now() + chrono::TimeDelta::hours(1);
        let mut edited = loaded.clone();
        edited.title = "Xmas".into();
        edited.repeat = RepeatRule::EveryN {
            n: 2,
            unit: Unit::Weeks,
        };
        db.update_item(&mut edited, later).unwrap();
        let reloaded = db.get_item(&item.id).unwrap().unwrap();
        assert_eq!(reloaded.title, "Xmas");
        assert_eq!(
            reloaded.repeat,
            RepeatRule::EveryN {
                n: 2,
                unit: Unit::Weeks
            }
        );
        assert_eq!(
            reloaded.updated_at, later,
            "updated_at must change on every edit"
        );
        assert_eq!(reloaded.created_at, item.created_at);
    }

    #[test]
    fn soft_delete_hides_but_keeps_row() {
        let db = Db::open_in_memory().unwrap();
        let item = Item::new(Kind::Task, "gone", now());
        db.insert_item(&item).unwrap();
        db.delete_item(&item.id, now()).unwrap();
        assert!(db.list_items().unwrap().is_empty());
        assert!(db.get_item(&item.id).unwrap().unwrap().deleted);
        assert!(matches!(
            db.delete_item(&item.id, now()),
            Err(DbError::NotFound(_))
        ));
    }

    #[test]
    fn completing_a_plain_task_logs_it() {
        let mut db = Db::open_in_memory().unwrap();
        let mut task = Item::new(Kind::Task, "pay rent", now());
        task.date = Some(d(2026, 10, 7)); // yesterday -> overdue
        task.priority = Priority::High;
        db.insert_item(&task).unwrap();

        let next = db
            .complete_task(&task.id, noon(d(2026, 10, 8)), now())
            .unwrap();
        assert!(next.is_none());
        assert!(db.get_item(&task.id).unwrap().unwrap().is_completed());

        let log = db.list_completions().unwrap();
        assert_eq!(log.len(), 1);
        assert_eq!(log[0].item_id, task.id);
        assert_eq!(log[0].title_snapshot, "pay rent");
        assert_eq!(log[0].priority_snapshot, Priority::High);
        assert!(log[0].was_overdue);

        // Completing again does nothing.
        assert!(
            db.complete_task(&task.id, noon(d(2026, 10, 8)), now())
                .unwrap()
                .is_none()
        );
        assert_eq!(db.list_completions().unwrap().len(), 1);
    }

    #[test]
    fn a_timed_task_done_after_its_time_on_its_day_is_on_time() {
        let mut db = Db::open_in_memory().unwrap();
        // Two copies of a task due Thursday at 2 PM.
        let mut same_day = Item::new(Kind::Task, "call the bank", now());
        same_day.date = Some(d(2026, 10, 8));
        same_day.due_time = NaiveTime::from_hms_opt(14, 0, 0);
        let mut next_day = same_day.clone();
        next_day.id = new_id();
        db.insert_item(&same_day).unwrap();
        db.insert_item(&next_day).unwrap();

        // Done at 2:30 PM that day: half an hour after the time, but still on time.
        let half_past_two = d(2026, 10, 8).and_hms_opt(14, 30, 0).unwrap();
        db.complete_task(&same_day.id, half_past_two, now())
            .unwrap();
        // Done at midnight, as Friday starts: late.
        let midnight = d(2026, 10, 9).and_hms_opt(0, 0, 0).unwrap();
        db.complete_task(&next_day.id, midnight, now()).unwrap();

        let log = db.list_completions().unwrap();
        // `find` returns the first entry for each task (an `Option`, so `unwrap` in a test).
        let flag = |id: &str| log.iter().find(|c| c.item_id == id).unwrap().was_overdue;
        assert!(!flag(&same_day.id));
        assert!(flag(&next_day.id));
    }

    #[test]
    fn completing_a_repeating_task_creates_next_instance() {
        let mut db = Db::open_in_memory().unwrap();
        let mut task = Item::new(Kind::Task, "water plants", now());
        task.date = Some(d(2026, 10, 8));
        task.repeat = RepeatRule::Weekly;
        task.notes = Some("the big fern too".into());
        db.insert_item(&task).unwrap();

        let next = db
            .complete_task(&task.id, noon(d(2026, 10, 8)), now())
            .unwrap()
            .expect("weekly task should create a new instance");
        assert_ne!(next.id, task.id);
        assert_eq!(next.date, Some(d(2026, 10, 15)));
        assert_eq!(next.title, "water plants");
        assert_eq!(next.notes.as_deref(), Some("the big fern too"));
        assert!(!next.is_completed());

        // Both rows exist: the old one as history, the new one open.
        let items = db.list_items().unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items.iter().filter(|i| i.is_completed()).count(), 1);
        assert!(!db.list_completions().unwrap()[0].was_overdue);
    }

    #[test]
    fn edits_stamp_past_a_stored_time_from_the_future() {
        // A version synced from a device whose clock runs 10 minutes fast.
        let db = Db::open_in_memory().unwrap();
        let ahead = now() + chrono::TimeDelta::minutes(10);
        let mut item = Item::new(Kind::Task, "from fast clock", ahead);
        db.insert_item(&item).unwrap();

        // Editing it "now" must still produce a newer timestamp than the stored one.
        db.update_item(&mut item, now()).unwrap();
        let one_ms = chrono::TimeDelta::milliseconds(1);
        assert_eq!(item.updated_at, ahead + one_ms);
        db.delete_item(&item.id, now()).unwrap();
        let deleted = db.get_item(&item.id).unwrap().unwrap();
        assert_eq!(deleted.updated_at, ahead + one_ms + one_ms);
    }

    #[test]
    fn local_completion_flow_is_unchanged_with_derived_ids() {
        // Existing phase 1 data: a repeating task with a random (v4) id, plus another item and
        // an old completion that must not be touched.
        let mut db = Db::open_in_memory().unwrap();
        let mut task = Item::new(Kind::Task, "water plants", now());
        task.date = Some(d(2026, 10, 8));
        task.repeat = RepeatRule::Weekly;
        db.insert_item(&task).unwrap();
        let bystander = Item::new(Kind::Event, "untouched", now());
        db.insert_item(&bystander).unwrap();
        let old_completion = Completion {
            id: new_id(),
            item_id: new_id(),
            completed_at: now() - chrono::TimeDelta::days(3),
            title_snapshot: "older".into(),
            priority_snapshot: Priority::Low,
            was_overdue: false,
        };
        db.insert_completion(&old_completion).unwrap();

        // Complete it, then complete the next instance too: a chain of three.
        let second = db
            .complete_task(&task.id, noon(d(2026, 10, 8)), now())
            .unwrap()
            .unwrap();
        let later = now() + chrono::TimeDelta::days(7);
        let third = db
            .complete_task(&second.id, noon(d(2026, 10, 15)), later)
            .unwrap()
            .unwrap();

        // Same visible results as before: dates, titles, history rows, one log entry each.
        assert_eq!(second.date, Some(d(2026, 10, 15)));
        assert_eq!(third.date, Some(d(2026, 10, 22)));
        assert_eq!(db.list_items().unwrap().len(), 4);
        assert_eq!(db.get_item(&bystander.id).unwrap().unwrap(), bystander);
        let log = db.list_completions().unwrap();
        assert_eq!(log.len(), 3);
        assert_eq!(log[0], old_completion, "old rows are never rewritten");

        // The new ids are the derived ones, all distinct.
        assert_eq!(second.id, derived_id(DerivedId::NextInstance, &task.id));
        assert_eq!(third.id, derived_id(DerivedId::NextInstance, &second.id));
        assert_eq!(log[1].id, derived_id(DerivedId::Completion, &task.id));
        assert_eq!(log[2].id, derived_id(DerivedId::Completion, &second.id));
        assert_ne!(log[1].id, log[2].id);
    }

    #[test]
    fn completing_when_synced_copies_already_exist_keeps_them() {
        // Another device completed this task first and its rows already synced here, but the
        // task itself still looks open locally (its update hasn't arrived yet).
        let mut db = Db::open_in_memory().unwrap();
        let mut task = Item::new(Kind::Task, "weekly review", now());
        task.date = Some(d(2026, 10, 8));
        task.repeat = RepeatRule::Weekly;
        db.insert_item(&task).unwrap();
        let mut theirs = Item::new(Kind::Task, "weekly review (theirs)", now());
        theirs.id = derived_id(DerivedId::NextInstance, &task.id);
        db.insert_item(&theirs).unwrap();

        let next = db
            .complete_task(&task.id, noon(d(2026, 10, 8)), now())
            .unwrap()
            .unwrap();
        assert_eq!(
            next, theirs,
            "the existing copy wins, no duplicate-id error"
        );
        assert_eq!(db.list_items().unwrap().len(), 2);
    }

    #[test]
    fn settings_upsert() {
        let db = Db::open_in_memory().unwrap();
        assert_eq!(db.get_setting(settings_keys::THEME).unwrap(), None);
        db.set_setting(settings_keys::THEME, "Nord").unwrap();
        db.set_setting(settings_keys::THEME, "Dracula").unwrap();
        assert_eq!(
            db.get_setting(settings_keys::THEME).unwrap().as_deref(),
            Some("Dracula")
        );
    }

    #[test]
    fn opening_a_non_database_file_is_a_friendly_error() {
        let dir = std::env::temp_dir().join(format!("zerohour-test-{}", new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("not-a-db.db");
        std::fs::write(
            &path,
            "this is definitely not sqlite, just some text padding it out",
        )
        .unwrap();
        let err = Db::open(&path).err().expect("should fail");
        assert!(matches!(err, DbError::Open { .. }), "got {err:?}");
        assert!(err.to_string().contains("not-a-db.db"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn file_database_persists_between_opens() {
        let dir = std::env::temp_dir().join(format!("zerohour-test-{}", new_id()));
        let path = dir.join("nested").join("z.db"); // nested folder gets created
        {
            let db = Db::open(&path).unwrap();
            db.insert_item(&Item::new(Kind::Task, "persist me", now()))
                .unwrap();
        } // `db` dropped here -> connection closed
        let db = Db::open(&path).unwrap();
        assert_eq!(db.list_items().unwrap()[0].title, "persist me");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    // ---- undo ------------------------------------------------------------------------

    /// Marks the item's *current* version as known to sync, as a push or pull would.
    fn mark_item_synced(db: &Db, id: &str) {
        let updated = db.get_item(id).unwrap().unwrap().updated_at;
        db.conn
            .execute(
                "INSERT OR REPLACE INTO sync_docs (doc_id, rev, synced_updated_at)
                 VALUES (?1, '1-x', ?2)",
                params![format!("item:{id}"), ts_to_db(updated)],
            )
            .unwrap();
    }

    /// A weekly task due Oct 8, stored, for the Done-undo tests.
    fn weekly_task(db: &Db) -> Item {
        let mut task = Item::new(Kind::Task, "water plants", now());
        task.date = Some(d(2026, 10, 8));
        task.repeat = RepeatRule::Weekly;
        db.insert_item(&task).unwrap();
        task
    }

    #[test]
    fn undo_delete_brings_the_item_back_as_a_newer_edit() {
        let db = Db::open_in_memory().unwrap();
        let item = Item::new(Kind::Task, "call mum", now());
        db.insert_item(&item).unwrap();
        let later = now() + chrono::TimeDelta::minutes(1);
        db.delete_item(&item.id, later).unwrap();
        let deleted_at = db.get_item(&item.id).unwrap().unwrap().updated_at;

        let undo_at = later + chrono::TimeDelta::seconds(3);
        assert_eq!(
            db.undo_delete(&item.id, undo_at).unwrap(),
            UndoOutcome::Undone
        );
        let back = db.get_item(&item.id).unwrap().unwrap();
        assert!(!back.deleted);
        assert!(back.updated_at > deleted_at, "newer than the delete");
        assert_eq!(back.title, "call mum");
        assert_eq!(db.list_items().unwrap().len(), 1);
    }

    #[test]
    fn undo_delete_works_when_only_the_version_before_the_delete_was_synced() {
        let db = Db::open_in_memory().unwrap();
        let item = Item::new(Kind::Task, "call mum", now());
        db.insert_item(&item).unwrap();
        mark_item_synced(&db, &item.id); // the server has the live version
        db.delete_item(&item.id, now() + chrono::TimeDelta::minutes(1))
            .unwrap();
        let undo_at = now() + chrono::TimeDelta::minutes(2);
        assert_eq!(
            db.undo_delete(&item.id, undo_at).unwrap(),
            UndoOutcome::Undone
        );
    }

    #[test]
    fn undo_delete_is_refused_once_the_delete_is_synced() {
        let db = Db::open_in_memory().unwrap();
        let item = Item::new(Kind::Task, "call mum", now());
        db.insert_item(&item).unwrap();
        db.delete_item(&item.id, now() + chrono::TimeDelta::minutes(1))
            .unwrap();
        mark_item_synced(&db, &item.id); // the deleted version reached the server
        let before = db.get_item(&item.id).unwrap().unwrap();

        let undo_at = now() + chrono::TimeDelta::minutes(2);
        assert_eq!(
            db.undo_delete(&item.id, undo_at).unwrap(),
            UndoOutcome::AlreadySynced
        );
        assert_eq!(db.get_item(&item.id).unwrap().unwrap(), before, "untouched");
    }

    #[test]
    fn undo_delete_of_a_live_or_unknown_item() {
        let db = Db::open_in_memory().unwrap();
        let item = Item::new(Kind::Event, "launch", now());
        db.insert_item(&item).unwrap();
        assert_eq!(
            db.undo_delete(&item.id, now()).unwrap(),
            UndoOutcome::ChangedSince
        );
        assert!(matches!(
            db.undo_delete("no-such-id", now()),
            Err(DbError::NotFound(_))
        ));
    }

    #[test]
    fn undo_complete_of_a_repeating_task_restores_items_log_and_stats() {
        let mut db = Db::open_in_memory().unwrap();
        let task = weekly_task(&db);
        let local = noon(d(2026, 10, 8));
        let stats_before = crate::stats::compute(
            &db.list_completions().unwrap(),
            &db.list_items().unwrap(),
            local,
            &Utc,
        );

        let done_at = now() + chrono::TimeDelta::minutes(1);
        let next = db.complete_task(&task.id, local, done_at).unwrap().unwrap();
        assert_eq!(db.list_completions().unwrap().len(), 1);

        let undo_at = done_at + chrono::TimeDelta::seconds(3);
        assert_eq!(
            db.undo_complete(&task.id, undo_at).unwrap(),
            UndoOutcome::Undone
        );

        // The task is open again (only its timestamp moved on), the next instance and the
        // log entry are gone, and the stats are exactly as before.
        let reopened = db.get_item(&task.id).unwrap().unwrap();
        assert_eq!(reopened.completed_at, None);
        assert!(reopened.updated_at > done_at);
        assert_eq!(
            Item {
                updated_at: task.updated_at,
                ..reopened
            },
            task
        );
        assert_eq!(db.get_item(&next.id).unwrap(), None);
        assert!(db.list_completions().unwrap().is_empty());
        let stats_after = crate::stats::compute(
            &db.list_completions().unwrap(),
            &db.list_items().unwrap(),
            local,
            &Utc,
        );
        assert_eq!(stats_after, stats_before);

        // And it can be completed again normally, with the same derived ids.
        let again = db.complete_task(&task.id, local, undo_at).unwrap().unwrap();
        assert_eq!(again.id, next.id);
    }

    #[test]
    fn undo_complete_of_a_one_off_task_and_of_the_last_in_a_series() {
        let mut db = Db::open_in_memory().unwrap();
        let one_off = Item::new(Kind::Task, "post the letter", now());
        db.insert_item(&one_off).unwrap();
        // "daily until Oct 8", done on Oct 8: no next instance.
        let mut last = Item::new(Kind::Task, "advent quiz", now());
        last.date = Some(d(2026, 10, 8));
        last.repeat = RepeatRule::Daily;
        last.end_date = Some(d(2026, 10, 8));
        db.insert_item(&last).unwrap();

        for id in [&one_off.id, &last.id] {
            let next = db.complete_task(id, noon(d(2026, 10, 8)), now()).unwrap();
            assert_eq!(next, None);
            assert_eq!(db.undo_complete(id, now()).unwrap(), UndoOutcome::Undone);
            assert_eq!(db.get_item(id).unwrap().unwrap().completed_at, None);
        }
        assert!(db.list_completions().unwrap().is_empty());
        assert_eq!(db.list_items().unwrap().len(), 2);
    }

    #[test]
    fn undo_complete_is_refused_when_the_next_instance_was_changed() {
        let mut db = Db::open_in_memory().unwrap();
        let task = weekly_task(&db);
        let mut next = db
            .complete_task(&task.id, noon(d(2026, 10, 8)), now())
            .unwrap()
            .unwrap();
        next.title = "water the big plants".into();
        db.update_item(&mut next, now() + chrono::TimeDelta::minutes(1))
            .unwrap();

        let undo_at = now() + chrono::TimeDelta::minutes(2);
        assert_eq!(
            db.undo_complete(&task.id, undo_at).unwrap(),
            UndoOutcome::ChangedSince
        );
        assert!(db.get_item(&task.id).unwrap().unwrap().is_completed());
        assert_eq!(
            db.get_item(&next.id).unwrap().unwrap().title,
            "water the big plants"
        );
        assert_eq!(db.list_completions().unwrap().len(), 1);
    }

    #[test]
    fn undo_complete_is_refused_once_anything_it_wrote_is_known_to_sync() {
        // Each case marks a different row as synced; each must refuse and change nothing.
        for case in ["task", "completion", "next"] {
            let mut db = Db::open_in_memory().unwrap();
            let task = weekly_task(&db);
            let next = db
                .complete_task(&task.id, noon(d(2026, 10, 8)), now())
                .unwrap()
                .unwrap();
            match case {
                "task" => mark_item_synced(&db, &task.id),
                "next" => mark_item_synced(&db, &next.id),
                _ => {
                    let doc = format!("completion:{}", derived_id(DerivedId::Completion, &task.id));
                    db.conn
                        .execute(
                            "INSERT INTO sync_docs (doc_id, rev) VALUES (?1, '1-x')",
                            [doc],
                        )
                        .unwrap();
                }
            }
            assert_eq!(
                db.undo_complete(&task.id, now()).unwrap(),
                UndoOutcome::AlreadySynced,
                "{case}"
            );
            assert!(
                db.get_item(&task.id).unwrap().unwrap().is_completed(),
                "{case}"
            );
            assert!(db.get_item(&next.id).unwrap().is_some(), "{case}");
            assert_eq!(db.list_completions().unwrap().len(), 1, "{case}");
        }
    }

    #[test]
    fn undo_complete_of_an_open_task_an_event_or_an_unknown_id() {
        let mut db = Db::open_in_memory().unwrap();
        let task = weekly_task(&db);
        assert_eq!(
            db.undo_complete(&task.id, now()).unwrap(),
            UndoOutcome::ChangedSince
        );
        let event = Item::new(Kind::Event, "launch", now());
        db.insert_item(&event).unwrap();
        assert!(matches!(
            db.undo_complete(&event.id, now()),
            Err(DbError::NotFound(_))
        ));
        assert!(matches!(
            db.undo_complete("no-such-id", now()),
            Err(DbError::NotFound(_))
        ));
    }
}
