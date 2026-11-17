//! SQL schema management, ported from core/init.py (DatabaseSchema).
//! Includes the executescript statement splitter from core/sql.py
//! (_split_statements): splits on `;` while skipping string literals,
//! backtick identifiers and comments.

use sqlx::{MySql, Transaction};

use crate::error::{ArcError, ArcResult};

pub const SCHEMA_FILES: &[&str] = &["tables.sql", "log_tables.sql", "deleted_tables.sql"];

/// Split a SQL script into single statements (port of _split_statements).
pub fn split_statements(script: &str) -> Vec<String> {
    let bytes: Vec<char> = script.chars().collect();
    let mut statements = Vec::new();
    let mut buf = String::new();
    let mut i = 0usize;
    let length = bytes.len();

    while i < length {
        let ch = bytes[i];

        if ch == '\'' || ch == '"' || ch == '`' {
            let quote = ch;
            buf.push(ch);
            i += 1;
            while i < length {
                let cj = bytes[i];
                buf.push(cj);
                if cj == quote {
                    if i + 1 < length && bytes[i + 1] == quote {
                        buf.push(bytes[i + 1]);
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                if cj == '\\' && quote != '`' && i + 1 < length {
                    buf.push(bytes[i + 1]);
                    i += 2;
                    continue;
                }
                i += 1;
            }
            continue;
        }

        // line comment -- or #
        if ch == '-'
            && i + 1 < length
            && bytes[i + 1] == '-'
            && (i + 2 >= length || matches!(bytes[i + 2], ' ' | '\t' | '\r' | '\n'))
        {
            let j = find_newline(&bytes, i);
            push_slice(&mut buf, &bytes, i, j);
            i = j;
            continue;
        }
        if ch == '#' {
            let j = find_newline(&bytes, i);
            push_slice(&mut buf, &bytes, i, j);
            i = j;
            continue;
        }

        // block comment
        if ch == '/' && i + 1 < length && bytes[i + 1] == '*' {
            let j = find_close(&bytes, i + 2, &['*', '/']);
            push_slice(&mut buf, &bytes, i, j);
            i = j;
            continue;
        }

        if ch == ';' {
            let statement = buf.trim().to_string();
            if !statement.is_empty() {
                statements.push(statement);
            }
            buf.clear();
            i += 1;
            continue;
        }

        buf.push(ch);
        i += 1;
    }

    let statement = buf.trim().to_string();
    if !statement.is_empty() {
        statements.push(statement);
    }
    statements
}

fn find_newline(chars: &[char], from: usize) -> usize {
    for (i, c) in chars.iter().enumerate().skip(from) {
        if *c == '\n' {
            return i + 1;
        }
    }
    chars.len()
}

fn find_close(chars: &[char], from: usize, pat: &[char]) -> usize {
    let mut i = from;
    while i + 1 < chars.len() {
        if chars[i] == pat[0] && chars[i + 1] == pat[1] {
            return i + 2;
        }
        i += 1;
    }
    chars.len()
}

fn push_slice(buf: &mut String, chars: &[char], start: usize, end: usize) {
    for c in &chars[start..end.min(chars.len())] {
        buf.push(*c);
    }
}

/// Execute all schema files (DatabaseSchema.create_tables).
pub async fn create_tables(tx: &mut Transaction<'static, MySql>) -> ArcResult<()> {
    let cfg = crate::config::config();
    for file in SCHEMA_FILES {
        let path = std::path::Path::new(&cfg.database_init_path).join(file);
        let content = std::fs::read_to_string(&path).map_err(|e| {
            ArcError::new(format!("cannot read schema file {}: {e}", path.display()))
        })?;
        for statement in split_statements(&content) {
            if let Err(e) = sqlx::query(&statement).execute(&mut **tx).await {
                return Err(
                    ArcError::new(format!("schema statement failed in {file}: {e}")).status(500),
                );
            }
        }
    }
    Ok(())
}

pub async fn get_main_version(tx: &mut Transaction<'static, MySql>) -> ArcResult<Option<String>> {
    let tables = crate::db::kv::existing_tables(tx).await;
    if !tables.iter().any(|t| t == "config") {
        return Ok(None);
    }
    let row: Option<(String,)> = sqlx::query_as("select value from config where id = 'version'")
        .fetch_optional(&mut **tx)
        .await?;
    Ok(row.map(|r| r.0))
}

pub async fn get_log_version(tx: &mut Transaction<'static, MySql>) -> ArcResult<Option<String>> {
    let tables = crate::db::kv::existing_tables(tx).await;
    if !tables.iter().any(|t| t == "log_cache") {
        return Ok(None);
    }
    let row: Option<(String,)> =
        sqlx::query_as("select value from log_cache where cache_key = 'version'")
            .fetch_optional(&mut **tx)
            .await?;
    Ok(row.map(|r| r.0))
}

pub async fn set_main_version(tx: &mut Transaction<'static, MySql>) -> ArcResult<()> {
    sqlx::query("replace into config values('version', ?)")
        .bind(crate::constant::ARCAEA_DATABASE_VERSION)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

pub async fn set_log_version(tx: &mut Transaction<'static, MySql>) -> ArcResult<()> {
    sqlx::query("replace into log_cache values('version', ?, -1)")
        .bind(crate::constant::ARCAEA_LOG_DATABASE_VERSION)
        .execute(&mut **tx)
        .await?;
    Ok(())
}
