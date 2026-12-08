// Database connection setup, schema initialization, and query helpers for the embedded SQLite store.
// Every peg process (server, CLI, TUI) opens a connection through `open()` or `open_in_memory()`.
// The repositories in `project`, `task`, and `agent` map rows through `FromRow` and run
// statements through `query_all`, `query_opt`, and `immediate`.
//
// A server should send every write through one connection and serve reads from others.
// SQLite's busy wait is unfair: connections writing in tight loops can starve another
// connection past its busy timeout, which then fails with `SQLITE_BUSY`.

use rusqlite::types::FromSql;
use rusqlite::{Connection, Params, Row, Statement, Transaction, TransactionBehavior};

use crate::error::{Error, Result};
use crate::validate;

const SCHEMA: &str = include_str!("../schema.sql");

/// Version of `schema.sql`, stored in every database file as `PRAGMA user_version`. Bump
/// it with each schema change: `CREATE TABLE IF NOT EXISTS` leaves the tables of an older
/// file on their old definitions, so `open` refuses a file stamped with another version.
const SCHEMA_VERSION: i64 = 2;

/// Prepared statements kept per connection. The repositories issue about 40 distinct
/// statements, and rusqlite's default of 16 would re-prepare most of them on a busy server.
const STATEMENT_CACHE_CAPACITY: usize = 64;

/// Opens a SQLite database at `path` and initializes the schema.
/// Reopening an existing database is safe because the schema uses `IF NOT EXISTS`.
/// Fails with `SchemaVersion` for a database created under another schema version, and
/// with `InvalidInput` for a blank path, which SQLite would open as a temporary database
/// that is discarded on close.
pub fn open(path: &str) -> Result<Connection> {
    validate::non_blank("database path", path)?;
    initialize(Connection::open(path)?, path)
}

/// Opens an in-memory SQLite database with the full schema applied.
pub fn open_in_memory() -> Result<Connection> {
    open(":memory:")
}

/// Writes a consistent snapshot of the database to a new file at `path`, safe while other
/// connections write. Fails if `path` is blank or exists, or `conn` has an open transaction.
pub fn backup(conn: &Connection, path: &str) -> Result<()> {
    validate::non_blank("backup path", path)?;
    conn.execute("VACUUM INTO ?1", [path])?;
    Ok(())
}

/// Checks the schema version, then applies per-connection pragmas and creates missing
/// tables and indexes. A database without tables is new: it is stamped with
/// `SCHEMA_VERSION` before any table exists, so a concurrent first open never finds
/// tables without a version.
fn initialize(conn: Connection, path: &str) -> Result<Connection> {
    conn.set_prepared_statement_cache_capacity(STATEMENT_CACHE_CAPACITY);
    let (found, is_new): (i64, bool) = conn.query_row(
        "SELECT user_version, NOT EXISTS (SELECT 1 FROM sqlite_schema) FROM pragma_user_version",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    if is_new {
        conn.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    } else if found != SCHEMA_VERSION {
        return Err(Error::SchemaVersion {
            path: path.into(),
            found,
            expected: SCHEMA_VERSION,
        });
    }
    conn.execute_batch(SCHEMA)?;
    Ok(conn)
}

/// `FromRow` builds a domain value from a result row by column name.
/// Name-based lookup lets queries select `*` or `RETURNING *` without positional coupling.
pub(crate) trait FromRow: Sized {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self>;
}

/// Implements `FromRow` for a struct whose field names match its column names. List the
/// fields in table order: `next_column` then finds each one where it looks first.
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

/// Reads the column called `name` from `row` and moves `position` to the next column.
///
/// `position` is where the column sits when a query selects `*` and the struct lists its
/// fields in table order, so the usual read compares one column name. Reading by name
/// alone searches every column for every field, which was most of the cost of mapping a
/// row. A column that sits anywhere else is still found by name.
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
/// Unknown strings fail to parse instead of silently mapping to a default variant.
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
                        format!(concat!("unknown ", stringify!($name), " '{}'"), s),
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

/// Runs a cached statement and collects every row.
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
/// Steps the statement to its end before returning. An autocommit write with `RETURNING`
/// commits on its last step, so stopping at the first row would hand back a row whose
/// commit can still fail unreported.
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

/// Runs `f` inside a `BEGIN IMMEDIATE` transaction and commits when it succeeds.
/// Taking the write lock up front serializes check-then-write sequences across connections.
pub(crate) fn immediate<T>(conn: &Connection, f: impl FnOnce() -> Result<T>) -> Result<T> {
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
    let value = f()?;
    tx.commit()?;
    Ok(value)
}

/// Returns a new UUIDv7 primary key. The time-ordered prefix keeps B-tree inserts local.
pub(crate) fn new_id() -> String {
    uuid::Uuid::now_v7().to_string()
}

/// Splits a nullable-field patch into a "field is present" flag and its new value.
/// SQL pairs the flag with `IIF` so `Some(None)` clears a column and `None` keeps it.
pub(crate) fn patch<T>(field: Option<Option<T>>) -> (bool, Option<T>) {
    (field.is_some(), field.flatten())
}
