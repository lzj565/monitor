//! SQLite storage. A single writer connection behind a mutex: at a handful of
//! nodes reporting every few seconds, every statement here is sub-millisecond.
// ponytail: single global connection; move to a read pool if the dashboard ever
// blocks behind ingest.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, TryLockError};

use anyhow::{Context, Result};
use chrono::{DateTime, Datelike, Local, NaiveDate, Utc};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use serde::{Deserialize, Serialize};
use tokio::runtime::RuntimeFlavor;
use tracing::{info, warn};

use crate::{recurring::Recurring, zone::Zone};

pub fn error_code(e: &anyhow::Error) -> Option<rusqlite::ErrorCode> {
    e.chain().find_map(|cause| cause.downcast_ref::<rusqlite::Error>()?.sqlite_error_code())
}

pub struct Db {
    /// A read-only connection to the same file, for the history charts. A week
    /// of one node's probe results is a scan of 98 ms at four 60-second probes
    /// and 486 ms at eight 10-second ones. With four of the latter in flight on
    /// `conn`, every agent report and panel request behind them would wait 1.1 s
    /// at the median; with the scans here they wait 1.8 ms, as WAL lets this
    /// connection read while `conn` commits. `None` for `:memory:`, which a second
    /// connection cannot open.
    ///
    /// Declared before `conn` so that it closes first. The last connection to
    /// close folds the WAL into the database file and deletes it, which a
    /// read-only one cannot do, and a stopped hub would otherwise leave rows in
    /// a -wal that a copy of the database file alone misses.
    // ponytail: one reader, so chart requests queue behind one another, at most
    // `api::HISTORY_SLOTS` deep; a pool if that wait becomes visible.
    reader: Option<Mutex<Connection>>,
    conn: Mutex<Connection>,
    lost: AtomicBool,
    failing: Recurring,
}

/// The longest the reports' writes wait for their commit; see `Db::batched`.
pub const BATCH: std::time::Duration = std::time::Duration::from_secs(1);

/// The writer, holding the reports' open batch; see [`Db::batched`].
struct Batch<'a> {
    conn: MutexGuard<'a, Connection>,
    lost: &'a AtomicBool,
}

impl std::ops::Deref for Batch<'_> {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        &self.conn
    }
}

impl std::ops::DerefMut for Batch<'_> {
    fn deref_mut(&mut self) -> &mut Connection {
        &mut self.conn
    }
}

/// A statement that fails on a full disk or an I/O error can take the whole
/// batch with it, including bookings that already returned. Nothing else ends
/// the batch while this is held, so a connection back in autocommit means it
/// was rolled back.
impl Drop for Batch<'_> {
    fn drop(&mut self) {
        if self.conn.is_autocommit() {
            self.lost.store(true, Ordering::SeqCst);
        }
    }
}

impl Db {
    #[cfg(test)]
    pub fn execute_for_test(&self, sql: &str) {
        self.conn().execute_batch(sql).unwrap();
    }

    pub fn open(path: &str) -> Result<Self> {
        let conn = Connection::open(path)?;
        // Queried before CREATE TABLE runs: a file with no tables receives the
        // current schema directly rather than the history of how it was reached.
        let fresh = conn
            .query_row("SELECT COUNT(*) FROM sqlite_master WHERE type='table'", [], |r| r.get::<_, i64>(0))?
            == 0;
        conn.execute_batch(SCHEMA)?;
        let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        // Fresh/current schemas already get the idempotent declarations here.
        // Older databases create these tables inside migrate_to_10's transaction.
        if fresh || version >= 10 {
            conn.execute_batch(RESOURCE_SCHEMA)?;
        }
        restrict(path);

        migrate(&conn, if fresh { SCHEMA_VERSION } else { version })?;
        // A file from a release that kept no high marks gets them now, from its
        // rows. Otherwise deleting the newest node or probe before the next one
        // is created would lose its id, and `next_id` would issue it again.
        for table in ID_TABLES {
            put_setting(&conn, &format!("{table}_id_issued"), &issued(&conn, table)?.to_string())?;
        }
        let reader = match main_file(&conn) {
            file if file.is_empty() => None,
            file => Some(Mutex::new(read_only(&file)?)),
        };
        Ok(Self {
            reader,
            conn: Mutex::new(conn),
            lost: AtomicBool::new(false),
            failing: Recurring::new("committing the reports' writes"),
        })
    }

    /// The writer, with the reports' batch committed first: a transaction of
    /// its own cannot begin inside the batch, and what it reads or replaces -- a
    /// restore, a vacuum, an export -- must include it.
    fn conn(&self) -> MutexGuard<'_, Connection> {
        let conn = lock(&self.conn);
        self.settle(&conn);
        conn
    }

    /// The writer for what agents' reports write: the traffic booking, the
    /// minute's history row, `last_seen` and probe results. These join one open
    /// transaction, committed by [`Db::commit_batch`] every [`BATCH`] or by the
    /// next use of [`Db::conn`], rather than each committing on its own.
    ///
    /// Every node writes three rows a minute, each a commit that appends whole
    /// pages to the WAL: at 300 nodes reporting each second, 15 commits a second
    /// writing 76.6 KiB/s to disk, against 5.2 KiB/s batched. A hub stopped
    /// without warning loses the open batch, up to one [`BATCH`] of writes, on
    /// top of the minute a held reading already risks (`agent_ws::file`); the
    /// traffic totals stay as they were, since an uncommitted booking leaves the
    /// baseline the next one subtracts from. A batch rolled back while the hub
    /// runs is reported by [`Db::batch_lost`], so the held readings it booked
    /// are booked again.
    ///
    /// Begun IMMEDIATE, taking the write lock at once. A deferred batch whose
    /// first statement reads holds only that snapshot, and a write from another
    /// process meanwhile -- `--reset-password` against a running hub -- would
    /// fail every write in the batch until its commit.
    fn batched(&self) -> Result<Batch<'_>> {
        let conn = lock(&self.conn);
        // Also true after a batch was rolled back: the next write opens a new one.
        if conn.is_autocommit() {
            conn.execute_batch("BEGIN IMMEDIATE")?;
        }
        Ok(Batch { conn, lost: &self.lost })
    }

    /// The writer with the reports' batch left open, for reads on the reports'
    /// own path: through [`Db::conn`] they would commit it at their own rate.
    fn current(&self) -> MutexGuard<'_, Connection> {
        lock(&self.conn)
    }

    /// Commits the reports' open batch, if any; see [`Db::batched`].
    pub fn commit_batch(&self) {
        self.settle(&lock(&self.conn));
    }

    /// Commits the open batch, if any. One that fails to commit is rolled back
    /// rather than left open, where every later write would join a transaction
    /// that cannot commit.
    ///
    /// A full disk fails every batch until it is cleared, and is logged as a
    /// [`Recurring`] failure rather than once each [`BATCH`].
    fn settle(&self, conn: &Connection) {
        if conn.is_autocommit() {
            return;
        }
        match conn.execute_batch("COMMIT") {
            Ok(()) => {
                self.failing.succeeded();
            }
            Err(e) => {
                self.failing.failed(e.sqlite_error_code(), &e);
                let _ = conn.execute_batch("ROLLBACK");
                self.lost.store(true, Ordering::SeqCst);
            }
        }
    }

    /// Whether a batch was rolled back since the last call: the bookings in it
    /// returned, but none of them is stored.
    pub fn batch_lost(&self) -> bool {
        self.lost.swap(false, Ordering::SeqCst)
    }

    // ---- settings ----

    pub fn hub_zone(&self) -> Zone {
        Zone::hub(self.get("timezone").as_deref())
    }

    pub fn get(&self, key: &str) -> Option<String> {
        self.lookup(key).ok().flatten()
    }

    /// As [`Db::get`], with a failed read kept apart from an absent key, for a
    /// caller that would otherwise act on "nothing saved".
    pub fn lookup(&self, key: &str) -> Result<Option<String>> {
        setting(&self.conn(), key)
    }

    pub fn set(&self, key: &str, value: &str) -> Result<()> {
        put_setting(&self.conn(), key, value)
    }

    /// Stores the GitHub allow list and drops the bindings of the logins it no
    /// longer names, both or neither: a removal stored without its prune would
    /// leave the old account bound when the name is added back.
    pub fn set_github_allowed(&self, list: &str) -> Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let ids = setting(&tx, crate::auth::GITHUB_IDS)?.unwrap_or_default();
        put_setting(&tx, "github_allowed_users", list)?;
        put_setting(&tx, crate::auth::GITHUB_IDS, &crate::auth::keep_listed(&ids, list))?;
        tx.commit()?;
        Ok(())
    }

    /// The GitHub account id `login` is bound to, binding it to `id` when it has
    /// none; `None` when the allow list no longer names it. The list is read
    /// again under the writer lock: a save that removed the name during the
    /// OAuth exchange would otherwise be followed by a binding the removal was
    /// meant to clear.
    pub fn bind_github(&self, login: &str, id: &str) -> Result<Option<String>> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let list = setting(&tx, "github_allowed_users")?.unwrap_or_default();
        if !crate::auth::allowed_logins(&list).iter().any(|l| l == login) {
            return Ok(None);
        }
        let ids = setting(&tx, crate::auth::GITHUB_IDS)?.unwrap_or_default();
        if let Some(bound) = crate::auth::bound_id(&ids, login) {
            return Ok(Some(bound.to_owned()));
        }
        let pair = format!("{login}:{id}");
        put_setting(
            &tx,
            crate::auth::GITHUB_IDS,
            &if ids.is_empty() { pair } else { format!("{ids},{pair}") },
        )?;
        tx.commit()?;
        Ok(Some(id.to_owned()))
    }

    // ---- nodes ----

    pub fn nodes(&self) -> Result<Vec<Node>> {
        let conn = self.conn();
        let mut stmt = conn.prepare_cached(&format!("SELECT {NODE_COLUMNS} FROM node ORDER BY sort, id"))?;
        let rows = stmt.query_map([], |r| Ok(row_to_node(r)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn node(&self, id: i64) -> Result<Option<Node>> {
        Ok(self
            .conn()
            .query_row(&format!("SELECT {NODE_COLUMNS} FROM node WHERE id = ?1"), [id], |r| {
                Ok(row_to_node(r))
            })
            .optional()?)
    }
}

mod proxy_order;
use proxy_order::*;
mod components;
pub(super) use components::*;
mod maintenance;
mod nodes;
mod probes;
mod proxy_traffic;
mod resources;
mod schema;
mod sessions;
mod traffic;
use schema::*;
mod models;
pub(super) use models::*;
mod rows;
pub(super) use rows::*;

#[cfg(test)]
mod tests;

/// A string an agent reported, cut down to what may be shown. Control
/// characters break the panel's rows, and the characters markup is made of are
/// dropped because the value reaches a theme from a machine nobody has vouched
/// for: a theme that sets it as HTML would otherwise run a node's script in the
/// hub's origin, beside the administrator's session. No real OS name, kernel,
/// CPU model or host name contains any of them. `chars()` rather than bytes, so
/// the cut falls on a character boundary.
pub fn reported_text(raw: &str, max: usize) -> String {
    raw.chars().filter(|c| !c.is_control() && !matches!(c, '<' | '>' | '"' | '\'')).take(max).collect()
}

impl Db {
    /// The connection the history charts read through: the read-only one, or
    /// the writer for `:memory:`.
    ///
    /// A scan holds its snapshot throughout, and with chart requests queued the
    /// next begins as the last ends, so no commit's checkpoint would find the
    /// reader idle and the WAL would keep every commit for as long as anyone
    /// sent them: 20 MB in 20 s at 100 commits a second, from four requests kept
    /// in flight. Before the scan the reader is idle, and a checkpoint taken
    /// here resets the WAL itself. Past 4 MiB only, as without readers the WAL
    /// stays within the 1 MiB `journal_size_limit` plus one transaction.
    ///
    /// Without waiting: an export is the one other reader, and waiting on it
    /// would hold the writer, and every agent report behind it, for the busy
    /// timeout.
    ///
    /// The writer is taken after the reader here and must never be held while
    /// taking the reader.
    fn reader(&self) -> MutexGuard<'_, Connection> {
        let Some(reader) = &self.reader else { return self.conn() };
        let reader = reader.lock().unwrap_or_else(|e| e.into_inner());
        if let Ok(conn) = self.conn.try_lock() {
            self.settle(&conn);
        }
        if bytes_of(&format!("{}-wal", reader.path().unwrap_or_default())) > 4 << 20 {
            let conn = self.conn();
            let _ = conn.busy_timeout(std::time::Duration::ZERO);
            let _ = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
            let _ = conn.busy_timeout(std::time::Duration::from_secs(5));
        }
        reader
    }
}

mod external;
pub use external::internal_entry_key;
use external::EXTERNAL_SCHEMA;
