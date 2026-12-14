// Musika — a keyboard-driven music player.
// Copyright (C) 2026 rPlakama <rPlakama@proton.me>
//
// This program is free software; you can redistribute it and/or modify
// it under the terms of the GNU General Public License as published by
// the Free Software Foundation; either version 2 of the License, or
// (at your option) any later version.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
// GNU General Public License for more details.
//
// You should have received a copy of the GNU General Public License
// along with this program; if not, see <https://www.gnu.org/licenses/>.

//! Shared maintenance scaffolding for the derived caches (ARC-36).
//!
//! The cover/lyric/color stores each hand-rolled the same "drop rows whose
//! owner disappeared" loop. The domain SQL stays in the domain modules; only
//! the diff-and-delete scaffold lives here.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Context, Result};
use sqlx::AssertSqlSafe;
use sqlx::sqlite::SqlitePool;

/// Rows per `IN (...)` chunk for cross-database and by-id reads.
pub const IN_BATCH: usize = 500;

/// Rows per `INSERT` batch in [`insert_many`].
pub const INSERT_BATCH: usize = 32;

/// Makes concurrent writers of the same target use distinct temp files.
static TMP_GEN: AtomicU64 = AtomicU64::new(0);

pub fn write_atomic(dir: &Path, file: &str, bytes: &[u8]) -> Result<PathBuf> {
    let final_path = dir.join(file);
    let tmp_path = dir.join(format!(
        "{file}.{}.{}.tmp",
        std::process::id(),
        TMP_GEN.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::write(&tmp_path, bytes)
        .with_context(|| format!("failed to write {}", tmp_path.display()))?;
    if let Err(err) = std::fs::rename(&tmp_path, &final_path) {
        // FIX-10: a failed replace must not litter the cache directory.
        _ = std::fs::remove_file(&tmp_path);
        return Err(err).with_context(|| format!("failed to replace {}", final_path.display()));
    }
    Ok(final_path)
}

/// Deletes rows matched by one static `DELETE` statement and one bound key.
pub async fn delete_by<'e, E>(executor: E, sql: &'static str, key: &str) -> Result<()>
where
    E: sqlx::Executor<'e, Database = sqlx::Sqlite>,
{
    sqlx::query(sql).bind(key).execute(executor).await?;
    Ok(())
}

/// Appends a comma-separated `?` list and the closing parenthesis. Generic
/// over owned and borrowed ids, so scanned pages do not allocate just to bind.
pub fn push_in_list<S: AsRef<str>>(builder: &mut sqlx::QueryBuilder<sqlx::Sqlite>, ids: &[S]) {
    let mut separated = builder.separated(", ");
    for id in ids {
        separated.push_bind(id.as_ref());
    }
    separated.push_unseparated(")");
}

/// Anything that owns or borrows one SQLite connection, so a maintenance
/// helper can run several statements on it.
///
/// sqlx 0.9 dropped the `Executor` impls for `Transaction`/`PoolConnection`
/// (callers must dereference to the bare connection), so this trait keeps
/// [`delete_in`] usable from pools, transactions and bare connections alike.
pub trait SqliteConn {
    fn sqlite_conn(&mut self) -> &mut sqlx::SqliteConnection;
}

impl SqliteConn for sqlx::SqliteConnection {
    fn sqlite_conn(&mut self) -> &mut sqlx::SqliteConnection {
        self
    }
}

impl SqliteConn for sqlx::Transaction<'_, sqlx::Sqlite> {
    fn sqlite_conn(&mut self) -> &mut sqlx::SqliteConnection {
        self.as_mut()
    }
}

impl SqliteConn for sqlx::pool::PoolConnection<sqlx::Sqlite> {
    fn sqlite_conn(&mut self) -> &mut sqlx::SqliteConnection {
        self.as_mut()
    }
}

/// Deletes rows matched by an `... IN (` prefix and the bound ids.
///
/// The ids are bound in [`IN_BATCH`] chunks. A large queue snapshot or
/// download set used to bind every id in one statement, which can exceed
/// SQLite's bound-parameter limit (N-06).
pub async fn delete_in<C>(conn: &mut C, sql: &'static str, ids: &[String]) -> Result<()>
where
    C: SqliteConn + ?Sized,
{
    for chunk in ids.chunks(IN_BATCH) {
        let mut builder = sqlx::QueryBuilder::new(sql);
        push_in_list(&mut builder, chunk);
        builder.build().execute(conn.sqlite_conn()).await?;
    }
    Ok(())
}

/// Inserts `rows` under a static `INSERT ...` prefix, in bounded batches.
pub async fn insert_many<T, F>(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    sql: &'static str,
    rows: &[T],
    mut push_tuple: F,
) -> Result<()>
where
    F: FnMut(sqlx::query_builder::Separated<'_, sqlx::Sqlite, &'static str>, &T),
{
    for chunk in rows.chunks(INSERT_BATCH) {
        let mut query = sqlx::QueryBuilder::<sqlx::Sqlite>::new(sql);
        query.push_values(chunk, &mut push_tuple);
        query.build().execute(&mut **tx).await?;
    }
    Ok(())
}

/// Deletes rows from `derived` whose `key_col` is absent from `owner_ids`.
///
/// `table`/`key_col` are compile-time constants supplied by the caller (never
/// user input); the ids themselves are bound parameters. Returns the number of
/// removed rows.
pub async fn purge_missing(
    derived: &SqlitePool,
    table: &'static str,
    key_col: &'static str,
    owner_ids: &HashSet<String>,
) -> Result<usize> {
    let select = format!("SELECT {key_col} FROM {table}");
    let ids: Vec<String> = sqlx::query_scalar::<_, String>(AssertSqlSafe(select))
        .fetch_all(derived)
        .await?;
    delete_missing(derived, table, key_col, &ids, owner_ids).await
}

/// Twin of [`purge_missing`] that queries the owner table for **only the
/// derived ids** instead of materializing every owner.
///
/// The `songs` table can be far larger than the lyric/download/media cache, so
/// loading all song ids just to answer "does this cached id still exist?" was
/// the bigger allocation. Here the derived ids are collected (needed anyway),
/// then the owner pool is asked about them in 500-row chunks.
///
/// The table/column names are compile-time constants supplied by the caller;
/// ids are always bound.
pub async fn purge_missing_against(
    derived: &SqlitePool,
    table: &'static str,
    key_col: &'static str,
    owners: &SqlitePool,
    owner_table: &'static str,
    owner_col: &'static str,
) -> Result<usize> {
    let select = format!("SELECT {key_col} FROM {table}");
    let ids: Vec<String> = sqlx::query_scalar::<_, String>(AssertSqlSafe(select))
        .fetch_all(derived)
        .await?;
    if ids.is_empty() {
        return Ok(0);
    }

    let mut owner_ids: HashSet<String> = HashSet::with_capacity(ids.len());
    for chunk in ids.chunks(IN_BATCH) {
        let mut builder = sqlx::QueryBuilder::<sqlx::Sqlite>::new(format!(
            "SELECT {owner_col} FROM {owner_table} WHERE {owner_col} IN ("
        ));
        push_in_list(&mut builder, chunk);
        let found: Vec<String> = builder.build_query_scalar().fetch_all(owners).await?;
        owner_ids.extend(found);
    }
    delete_missing(derived, table, key_col, &ids, &owner_ids).await
}

async fn delete_missing(
    derived: &SqlitePool,
    table: &'static str,
    key_col: &'static str,
    ids: &[String],
    owner_ids: &HashSet<String>,
) -> Result<usize> {
    let stale: Vec<String> = ids
        .iter()
        .filter(|id| !owner_ids.contains(*id))
        .cloned()
        .collect();
    if stale.is_empty() {
        return Ok(0);
    }

    let mut tx = derived.begin().await?;
    for chunk in stale.chunks(IN_BATCH) {
        let mut builder = sqlx::QueryBuilder::<sqlx::Sqlite>::new(format!(
            "DELETE FROM {table} WHERE {key_col} IN ("
        ));
        push_in_list(&mut builder, chunk);
        builder.build().execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(stale.len())
}

/// Reads one value from a `(key, value)` metadata table (`table` is a
/// compile-time constant).
pub async fn meta_get<'e, E>(executor: E, table: &'static str, key: &str) -> Result<Option<String>>
where
    E: sqlx::Executor<'e, Database = sqlx::Sqlite>,
{
    let sql = format!("SELECT value FROM {table} WHERE key = ?1");
    let value = sqlx::query_scalar(AssertSqlSafe(sql))
        .bind(key)
        .fetch_optional(executor)
        .await?;
    Ok(value)
}

/// Reads one integer-valued metadata row; malformed values count as absent.
pub async fn meta_get_i64<'e, E>(executor: E, table: &'static str, key: &str) -> Result<Option<i64>>
where
    E: sqlx::Executor<'e, Database = sqlx::Sqlite>,
{
    Ok(meta_get(executor, table, key)
        .await?
        .and_then(|value| value.trim().parse().ok()))
}

/// Upserts one `(key, value)` row into a metadata table (`table` is a
/// compile-time constant).
pub async fn meta_set<'e, E>(
    executor: E,
    table: &'static str,
    key: &str,
    value: &str,
) -> Result<()>
where
    E: sqlx::Executor<'e, Database = sqlx::Sqlite>,
{
    let sql = format!(
        "INSERT INTO {table} (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value"
    );
    sqlx::query(AssertSqlSafe(sql))
        .bind(key)
        .bind(value)
        .execute(executor)
        .await?;
    Ok(())
}
