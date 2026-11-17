//! UserKVTable and full-unlock helpers, ported from core/sql.py.

use sqlx::{MySql, Transaction};

use crate::config::config;
use crate::error::{ArcError, ArcResult};

pub type Conn<'a> = &'a mut Transaction<'static, MySql>;

pub struct UserKVTable<'a> {
    pub conn: Conn<'a>,
    pub user_id: i64,
    pub class_name: String,
}

impl<'a> UserKVTable<'a> {
    pub fn new(conn: Conn<'a>, user_id: i64, class_name: &str) -> Self {
        Self {
            conn,
            user_id,
            class_name: class_name.to_string(),
        }
    }

    /// Get a kv value. Integer-looking strings are converted to int
    /// (MySQL returns all columns as strings for text columns).
    pub async fn get(&mut self, key: &str, idx: i64) -> ArcResult<Option<String>> {
        let row: Option<(Option<String>,)> = sqlx::query_as(
            "select value from user_kvdata where user_id = ? and class = ? and kv_key = ? and idx = ?",
        )
        .bind(self.user_id)
        .bind(&self.class_name)
        .bind(key)
        .bind(idx)
        .fetch_optional(&mut **self.conn)
        .await?;
        Ok(row.and_then(|r| r.0).filter(|v| !v.is_empty()))
    }

    pub async fn set(&mut self, key: &str, value: &str, idx: i64) -> ArcResult<()> {
        sqlx::query("replace into user_kvdata values(?,?,?,?,?)")
            .bind(self.user_id)
            .bind(&self.class_name)
            .bind(key)
            .bind(idx)
            .bind(value)
            .execute(&mut **self.conn)
            .await?;
        Ok(())
    }
}

pub const FULL_UNLOCK_KV_CLASS: &str = "settings";
pub const FULL_UNLOCK_KV_LEGACY_KEY: &str = "full_unlock";

/// feature -> kv key (core/sql.py FULL_UNLOCK_FEATURES)
pub fn full_unlock_key(feature: &str) -> Option<&'static str> {
    match feature {
        "character" => Some("full_unlock_character"),
        "world_song" => Some("full_unlock_world_song"),
        "world_unlock" => Some("full_unlock_world_unlock"),
        "online_banner" => Some("full_unlock_online_banner"),
        _ => None,
    }
}

pub async fn get_user_full_unlock(conn: Conn<'_>, user_id: Option<i64>, feature: &str) -> bool {
    let default = config().full_unlock_default;
    let key = match full_unlock_key(feature) {
        Some(k) => k,
        None => return default,
    };
    let user_id = match user_id {
        Some(u) => u,
        None => return default,
    };
    let mut kvd = UserKVTable::new(conn, user_id, FULL_UNLOCK_KV_CLASS);
    let mut x = match kvd.get(key, 0).await {
        Ok(v) => v,
        Err(_) => return default,
    };
    if x.is_none() {
        x = kvd.get(FULL_UNLOCK_KV_LEGACY_KEY, 0).await.unwrap_or(None);
    }
    match x {
        Some(v) => v.parse::<i64>().map(|n| n != 0).unwrap_or(!v.is_empty()),
        None => default,
    }
}

pub async fn set_user_full_unlock(
    conn: Conn<'_>,
    user_id: i64,
    feature: &str,
    value: bool,
) -> ArcResult<()> {
    let key = full_unlock_key(feature)
        .ok_or_else(|| ArcError::new(format!("Unknown full unlock feature: {feature}")))?;
    UserKVTable::new(conn, user_id, FULL_UNLOCK_KV_CLASS)
        .set(key, if value { "1" } else { "0" }, 0)
        .await
}

pub const DEFAULT_ADMIN_USER_ID: i64 = 2_000_000;

pub const USER_DATA_TABLES: &[&str] = &[
    "user",
    "login",
    "best_score",
    "unindexed_best_score",
    "user_char",
    "user_char_full",
    "recent30",
    "user_world",
    "songplay_token",
    "user_item",
    "user_save",
    "user_present",
    "user_redeem",
    "user_course",
    "user_mission",
    "user_kvdata",
    "user_role",
    "api_login",
    "web_notification_read",
    "web_password_reset",
    "web_ban_record",
    "web_ban_appeal",
];

pub const LOG_USER_DATA_TABLES: &[&str] = &[
    "log_user_score",
    "log_unindexed_score",
    "log_user_rating",
    "log_user_rating_history",
];

pub async fn existing_tables(conn: Conn<'_>) -> Vec<String> {
    let rows: Vec<(String,)> = sqlx::query_as(
        "select table_name from information_schema.tables where table_schema = database()",
    )
    .fetch_all(&mut **conn)
    .await
    .unwrap_or_default();
    rows.into_iter().map(|r| r.0).collect()
}

/// Delete all user data (core/sql.py remove_user_data).
pub async fn remove_user_data(conn: Conn<'_>, user_id: i64) -> ArcResult<()> {
    let tables = existing_tables(conn).await;
    for table in USER_DATA_TABLES {
        if tables.iter().any(|t| t == table) {
            let __sql1 = format!("delete from {table} where user_id = ?");
            sqlx::query(&__sql1)
                .bind(user_id)
                .execute(&mut **conn)
                .await?;
        }
    }
    if tables.iter().any(|t| t == "friend") {
        sqlx::query("delete from friend where user_id_me = ? or user_id_other = ?")
            .bind(user_id)
            .bind(user_id)
            .execute(&mut **conn)
            .await?;
    }
    if tables.iter().any(|t| t == "invite_code") {
        sqlx::query("update invite_code set used_by = null, used_at = null where used_by = ?")
            .bind(user_id)
            .execute(&mut **conn)
            .await?;
    }
    Ok(())
}

pub async fn remove_user_data_log(conn: Conn<'_>, user_id: i64) -> ArcResult<()> {
    let tables = existing_tables(conn).await;
    for table in LOG_USER_DATA_TABLES {
        if tables.iter().any(|t| t == table) {
            let __sql2 = format!("delete from {table} where user_id = ?");
            sqlx::query(&__sql2)
                .bind(user_id)
                .execute(&mut **conn)
                .await?;
        }
    }
    Ok(())
}
