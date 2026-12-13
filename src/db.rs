//! The database module opens SQLite connections and applies `schema.sql`. Repositories use its
//! query and transaction helpers to read and write domain records.

use rusqlite::types::FromSql;
use rusqlite::{
    Connection, OptionalExtension, Params, Row, Statement, Transaction, TransactionBehavior,
    TransactionState,
};

use crate::error::{Error, Result};
use crate::validate;

const SCHEMA: &str = include_str!("../schema.sql");

/// The repositories issue about 40 distinct statements. Rusqlite's default cache of 16
/// would re-prepare most of them on a busy server.
const STATEMENT_CACHE_CAPACITY: usize = 64;

/// Opens the SQLite database at `path` and applies the schema. Reopening is safe.
/// Fails with `InvalidInput` for a blank path, which SQLite would open as a discarded
/// temporary database.
pub fn open(path: &str) -> Result<Connection> {
    validate::non_blank("database path", path)?;
    initialize(Connection::open(path)?)
}

/// Opens an in-memory SQLite database with the full schema applied.
pub fn open_in_memory() -> Result<Connection> {
    open(":memory:")
}

/// Writes a consistent snapshot to a new file at `path`, even while other connections write.
/// Fails if `path` is blank or exists, or if `conn` has an open transaction.
pub fn backup(conn: &Connection, path: &str) -> Result<()> {
    validate::non_blank("backup path", path)?;
    conn.execute("VACUUM INTO ?1", [path])?;
    Ok(())
}

/// Configures the connection and creates missing tables and indexes from `schema.sql`.
/// Existing table definitions require an explicit migration when columns or constraints change.
fn initialize(conn: Connection) -> Result<Connection> {
    conn.set_prepared_statement_cache_capacity(STATEMENT_CACHE_CAPACITY);
    conn.execute_batch(SCHEMA)?;
    if rebuild_tasks(&conn)? {
        // Dropping the old table dropped its indexes.
        conn.execute_batch(SCHEMA)?;
    }
    Ok(conn)
}

/// Rebuilds `tasks` from `schema.sql` when its stored definition is outdated, since SQLite
/// cannot change a CHECK constraint in place. Follows SQLite's table rebuild procedure: with
/// foreign keys off, copy every row into a new table, swap it in, and check every reference
/// before committing. Returns whether it rebuilt the table.
fn rebuild_tasks(conn: &Connection) -> Result<bool> {
    if !tasks_outdated(conn)? {
        return Ok(false);
    }
    // `foreign_keys` cannot change inside a transaction, and dropping `tasks` with it on
    // would cascade to every table that references it.
    conn.pragma_update(None, "foreign_keys", false)?;
    let rebuilt = immediate(conn, || {
        // Another connection may have rebuilt it while this one waited for the lock.
        if !tasks_outdated(conn)? {
            return Ok(false);
        }
        let columns: String = conn.query_row(
            "SELECT group_concat(name, ', ') FROM pragma_table_info('tasks')",
            [],
            |row| row.get(0),
        )?;
        let create = tasks_definition().replacen(
            "CREATE TABLE IF NOT EXISTS tasks (",
            "CREATE TABLE tasks_rebuilt (",
            1,
        );
        conn.execute_batch(&format!(
            "{create};
             INSERT INTO tasks_rebuilt ({columns}) SELECT {columns} FROM tasks;
             DROP TABLE tasks;
             ALTER TABLE tasks_rebuilt RENAME TO tasks;"
        ))?;
        let broken: i64 =
            conn.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |row| {
                row.get(0)
            })?;
        if broken > 0 {
            return Err(Error::Conflict(
                format!("rebuilding tasks would break {broken} foreign key references").into(),
            ));
        }
        Ok(true)
    });
    conn.pragma_update(None, "foreign_keys", true)?;
    rebuilt
}

/// Text that only an up-to-date `tasks` definition contains: the `backlog` status, and the
/// CHECK branch that lets a human hold an active task without a lease.
const CURRENT_TASKS_MARKERS: [&str; 2] = [
    "'backlog'",
    "OR (lease_id IS NULL AND lease_expires_at IS NULL)",
];

/// Returns whether the stored `tasks` table predates any change in `CURRENT_TASKS_MARKERS`.
fn tasks_outdated(conn: &Connection) -> Result<bool> {
    let sql: Option<String> = conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'tasks'",
            [],
            |row| row.get(0),
        )
        .optional()?;
    Ok(sql.is_some_and(|sql| {
        !CURRENT_TASKS_MARKERS
            .iter()
            .all(|marker| sql.contains(marker))
    }))
}

/// Returns the `CREATE TABLE` statement for `tasks` from `schema.sql`, without its semicolon.
fn tasks_definition() -> &'static str {
    let start = SCHEMA
        .find("CREATE TABLE IF NOT EXISTS tasks (")
        .expect("schema.sql defines tasks");
    let end = SCHEMA[start..]
        .find("\n);")
        .expect("the tasks definition ends with `);` on its own line");
    &SCHEMA[start..start + end + 2]
}

/// [`FromRow`] builds a domain value from a result row by column name, so queries can select
/// `*` or `RETURNING *` without depending on column positions.
pub(crate) trait FromRow: Sized {
    /// Decodes a database row into the implementing type or returns the column conversion error.
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self>;
}

/// Implements [`FromRow`] for a struct whose fields match its column names. Listing fields in
/// table order lets [`next_column`] find each one at its expected position.
macro_rules! impl_from_row {
    ($ty:ty { $($field:ident),+ $(,)? }) => {
        impl $crate::db::FromRow for $ty {
            fn from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
                let mut position = 0;
                Ok(Self {
                    $($field: $crate::db::next_column(row, &mut position, stringify!($field))?),+
                })
            }
        }
    };
}
pub(crate) use impl_from_row;

/// Reads the next field for [`impl_from_row!`] by name if its expected position no longer matches,
/// then advances the cursor.
pub(crate) fn next_column<T: FromSql>(
    row: &Row<'_>,
    position: &mut usize,
    name: &str,
) -> rusqlite::Result<T> {
    let expected = *position;
    *position += 1;
    let statement: &Statement<'_> = row.as_ref();
    match statement.column_name(expected) {
        Ok(found) if found.eq_ignore_ascii_case(name) => row.get(expected),
        _ => row.get(name),
    }
}

/// Declares a text-backed enum with `as_str`, `FromStr`, and SQLite conversions.
/// Unknown strings fail to parse instead of mapping to a default variant.
macro_rules! sql_enum {
    ($(#[$meta:meta])* $vis:vis enum $name:ident { $($variant:ident => $text:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
        $vis enum $name { $(#[serde(rename = $text)] $variant),+ }

        impl $name {
            pub const ALL: &[Self] = &[$(Self::$variant),+];

            pub fn as_str(self) -> &'static str {
                match self { $(Self::$variant => $text),+ }
            }
        }

        impl std::str::FromStr for $name {
            type Err = $crate::error::Error;

            fn from_str(s: &str) -> $crate::error::Result<Self> {
                match s {
                    $($text => Ok(Self::$variant),)+
                    _ => Err($crate::error::Error::InvalidInput(
                        format!(concat!("unknown ", stringify!($name), " '{}'"), s).into(),
                    )),
                }
            }
        }

        impl rusqlite::types::ToSql for $name {
            fn to_sql(&self) -> rusqlite::Result<rusqlite::types::ToSqlOutput<'_>> {
                Ok(self.as_str().into())
            }
        }

        impl rusqlite::types::FromSql for $name {
            fn column_result(v: rusqlite::types::ValueRef<'_>) -> rusqlite::types::FromSqlResult<Self> {
                v.as_str()?.parse().map_err(|e| rusqlite::types::FromSqlError::Other(Box::new(e)))
            }
        }
    };
}
pub(crate) use sql_enum;

/// Runs a cached statement that returns no rows and reports how many rows it changed.
pub(crate) fn execute(conn: &Connection, sql: &str, params: impl Params) -> Result<usize> {
    Ok(conn.prepare_cached(sql)?.execute(params)?)
}

/// Runs a cached statement and collects every row as a [`FromRow`] value.
pub(crate) fn query_all<T: FromRow>(
    conn: &Connection,
    sql: &str,
    params: impl Params,
) -> Result<Vec<T>> {
    let mut stmt = conn.prepare_cached(sql)?;
    let rows = stmt
        .query_map(params, T::from_row)?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

/// Runs a cached statement that always yields a row, such as `INSERT ... RETURNING *`.
pub(crate) fn query_one<T: FromRow>(
    conn: &Connection,
    sql: &str,
    params: impl Params,
) -> Result<T> {
    query_opt(conn, sql, params)?.ok_or_else(|| rusqlite::Error::QueryReturnedNoRows.into())
}

/// Runs a cached statement and returns the first row, or `None` when no row matches.
/// Uses [`first_row`] to finish stepping through the statement.
pub(crate) fn query_opt<T: FromRow>(
    conn: &Connection,
    sql: &str,
    params: impl Params,
) -> Result<Option<T>> {
    first_row(conn, sql, params, T::from_row)
}

/// Runs a cached statement and maps its first row with `map`, or returns `None` when no
/// row matches.
///
/// Steps the statement to its end because an autocommit `RETURNING` write commits on its
/// last step. Stopping at the first row could hide a failed commit.
pub(crate) fn first_row<T>(
    conn: &Connection,
    sql: &str,
    params: impl Params,
    map: impl FnOnce(&Row<'_>) -> rusqlite::Result<T>,
) -> Result<Option<T>> {
    let mut stmt = conn.prepare_cached(sql)?;
    let mut rows = stmt.query(params)?;
    let Some(row) = rows.next()? else {
        return Ok(None);
    };
    let first = map(row)?;
    while rows.next()?.is_some() {}
    Ok(Some(first))
}

/// Runs `f` in a `BEGIN IMMEDIATE` transaction and commits if it succeeds.
/// Taking the write lock up front serializes check-then-write sequences across connections.
/// Inside an open transaction, such as a service composing several repository writes, `f`
/// runs in a savepoint instead, so a failure undoes only its own writes. A caller's deferred
/// transaction is upgraded to a write transaction first, so the savepoint's checks also run
/// under the write lock.
pub(crate) fn immediate<T>(conn: &Connection, f: impl FnOnce() -> Result<T>) -> Result<T> {
    if !conn.is_autocommit() {
        if conn.transaction_state(None::<&str>)? != TransactionState::Write {
            take_write_lock(conn)?;
        }
        return savepoint(conn, f);
    }
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
    let value = f()?;
    tx.commit()?;
    Ok(value)
}

/// Upgrades the open transaction to a write transaction, waiting for the write lock as
/// `BEGIN IMMEDIATE` does. A write that matches no rows still takes the lock. Fails with
/// `SQLITE_BUSY` when another connection committed since this transaction's snapshot.
fn take_write_lock(conn: &Connection) -> Result<()> {
    conn.prepare_cached("UPDATE projects SET id = id WHERE 0")?
        .execute([])?;
    Ok(())
}

/// Runs `f` in a deferred read transaction so its queries share one snapshot, then ends the
/// transaction. Inside an open transaction `f` already shares the caller's snapshot.
pub(crate) fn snapshot<T>(conn: &Connection, f: impl FnOnce() -> Result<T>) -> Result<T> {
    if !conn.is_autocommit() {
        return f();
    }
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Deferred)?;
    let value = f()?;
    tx.commit()?;
    Ok(value)
}

/// Runs `f` in a savepoint of the open transaction, releasing it on success and rolling back
/// to it on failure.
fn savepoint<T>(conn: &Connection, f: impl FnOnce() -> Result<T>) -> Result<T> {
    conn.execute_batch("SAVEPOINT nested")?;
    match f() {
        Ok(value) => {
            conn.execute_batch("RELEASE nested")?;
            Ok(value)
        }
        // SQLite may already have rolled back the whole transaction, as it does on a full
        // disk, taking the savepoint and the caller's earlier writes with it.
        Err(e) if conn.is_autocommit() => Err(Error::TransactionAborted(Box::new(e))),
        Err(e) => {
            // `f`'s error explains the failure even if undoing the savepoint fails too.
            let _ = conn.execute_batch("ROLLBACK TO nested; RELEASE nested");
            Err(e)
        }
    }
}

/// Returns a new UUIDv7 primary key, whose time-ordered prefix keeps B-tree inserts local.
pub(crate) fn new_id() -> String {
    uuid::Uuid::now_v7().to_string()
}

/// Splits a nullable-field patch into a presence flag and its new value. SQL pairs the flag
/// with `IIF`, so `Some(None)` clears a column and `None` keeps it.
pub(crate) fn patch<T>(field: Option<Option<T>>) -> (bool, Option<T>) {
    (field.is_some(), field.flatten())
}
