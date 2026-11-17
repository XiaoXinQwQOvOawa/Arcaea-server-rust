//! Database layer, ported from core/sql.py.
//!
//! - `connect_pool()`: build the sqlx MySqlPool.
//! - `ensure_database()`: CREATE DATABASE IF NOT EXISTS on first start.
//! - `with_conn()`: per-request connection with Python `Connect` semantics:
//!   * success          -> commit
//!   * ArcError         -> still commit (e.g. login-guard ban rows), propagate error
//!   * other error      -> rollback + error log, propagate
//! - Registration critical section via MySQL named lock `get_lock`.

pub mod kv;
pub mod query;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use once_cell::sync::Lazy;
use sqlx::mysql::{MySqlPool, MySqlPoolOptions};
use sqlx::{MySql, Transaction};

use crate::error::{ArcError, ArcResult};

pub type Conn<'a> = &'a mut Transaction<'static, MySql>;

static DB_READY: AtomicBool = AtomicBool::new(false);

pub fn connection_url_no_db() -> String {
    let cfg = crate::config::config();
    format!(
        "mysql://{}:{}@{}:{}/",
        cfg.mysql_user,
        urlencode(&cfg.mysql_password),
        cfg.mysql_host,
        cfg.mysql_port
    )
}

pub fn connection_url() -> String {
    let cfg = crate::config::config();
    format!(
        "mysql://{}:{}@{}:{}/{}",
        cfg.mysql_user,
        urlencode(&cfg.mysql_password),
        cfg.mysql_host,
        cfg.mysql_port,
        cfg.mysql_database
    )
}

fn urlencode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Build the main pool. `min_connections` small; sqlx opens lazily.
pub async fn connect_pool() -> Result<MySqlPool, sqlx::Error> {
    let cfg = crate::config::config();
    MySqlPoolOptions::new()
        .max_connections(20)
        .min_connections(1)
        .acquire_timeout(Duration::from_secs(cfg.mysql_connect_timeout.max(1) + 5))
        .connect(&connection_url())
        .await
}

/// CREATE DATABASE IF NOT EXISTS (core/sql.py ensure_database).
pub async fn ensure_database(pool_ref: Option<&MySqlPool>) -> ArcResult<()> {
    if DB_READY.load(Ordering::SeqCst) {
        return Ok(());
    }
    let cfg = crate::config::config();
    let database = cfg.mysql_database.trim().to_string();
    if database.is_empty() {
        return Err(ArcError::new("Config MYSQL_DATABASE is empty."));
    }
    if !cfg.mysql_auto_create_database {
        DB_READY.store(true, Ordering::SeqCst);
        return Ok(());
    }
    let url = connection_url_no_db();
    let pool = match pool_ref {
        Some(p) => p.clone(),
        None => MySqlPoolOptions::new()
            .max_connections(1)
            .acquire_timeout(Duration::from_secs(cfg.mysql_connect_timeout.max(1) + 5))
            .connect(&url)
            .await
            .map_err(|e| ArcError::new(format!("cannot connect to MySQL: {e}")).status(500))?,
    };
    let __sql1 = format!(
        "create database if not exists `{database}` default character set utf8mb4 collate utf8mb4_0900_ai_ci"
    );
    let _ = sqlx::query(&__sql1).execute(&pool).await?;
    if pool_ref.is_none() {
        pool.close().await;
    }
    DB_READY.store(true, Ordering::SeqCst);
    Ok(())
}

pub const LOCK_NAME: &str = "arcaea_db_critical_section";

/// Run `f` inside a transaction, replicating `Connect.__enter__/__exit__`:
/// - begin
/// - `get_lock` named lock (only when `with_lock`)
/// - on ArcError: commit then propagate
/// - on other error: rollback then propagate
/// - on success: commit
pub async fn with_conn<F, T>(f: F) -> ArcResult<T>
where
    F: for<'c> FnOnce(
        &'c mut Transaction<'static, MySql>,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = ArcResult<T>> + Send + 'c>,
    >,
{
    with_conn_opt(f, false).await
}

pub async fn with_conn_locked<F, T>(f: F) -> ArcResult<T>
where
    F: for<'c> FnOnce(
        &'c mut Transaction<'static, MySql>,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = ArcResult<T>> + Send + 'c>,
    >,
{
    with_conn_opt(f, true).await
}

async fn with_conn_opt<F, T>(f: F, with_lock: bool) -> ArcResult<T>
where
    F: for<'c> FnOnce(
        &'c mut Transaction<'static, MySql>,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = ArcResult<T>> + Send + 'c>,
    >,
{
    let pool = crate::state::db_pool();
    ensure_database(Some(&pool)).await?;

    let mut tx: Transaction<'static, MySql> = pool.begin().await?;

    if with_lock {
        let r: (i64,) = sqlx::query_as("select get_lock(?, 30)")
            .bind(LOCK_NAME)
            .fetch_one(&mut *tx)
            .await?;
        if r.0 != 1 {
            return Err(ArcError::new("Database is busy, please try again later."));
        }
    }

    let result = f(&mut tx).await;

    if with_lock {
        // Session-level GET_LOCK must be released before the connection
        // returns to the pool.
        let _ = sqlx::query("select release_lock(?)")
            .bind(LOCK_NAME)
            .execute(&mut *tx)
            .await;
    }

    match result {
        Ok(v) => {
            if let Err(e) = tx.commit().await {
                log::error!("commit failed: {e}");
                return Err(e.into());
            }
            Ok(v)
        }
        Err(e) if e.rollback_tx => {
            if let Err(rb) = tx.rollback().await {
                log::error!("rollback failed: {rb}");
            }
            Err(e)
        }
        Err(e) => {
            // ArcError still commits, exactly like the Python context manager.
            if let Err(c) = tx.commit().await {
                log::error!("commit failed: {c}");
            }
            Err(e)
        }
    }
}

/// Get a pool handle for one-off queries (e.g. `select exists`).
pub async fn acquire() -> ArcResult<sqlx::pool::PoolConnection<MySql>> {
    let pool = crate::state::db_pool();
    ensure_database(Some(&pool)).await?;
    Ok(pool.acquire().await?)
}

pub static CRITICAL_SECTION_SEMAPHORE: Lazy<Arc<tokio::sync::Mutex<()>>> =
    Lazy::new(|| Arc::new(tokio::sync::Mutex::new(())));
