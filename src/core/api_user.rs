//! Web API users / roles / powers, ported from core/api_user.py.

use std::sync::OnceLock;

use sqlx::{MySql, Transaction};

use crate::config::config;
use crate::error::{ArcError, ArcResult};
use crate::limiter::ArcLimiter;
use crate::util::{now_millis, rand_bytes, sha256_hex};

pub type Conn<'a> = &'a mut Transaction<'static, MySql>;

#[derive(Debug, Clone, Default)]
pub struct Power {
    pub power_id: String,
    pub caption: String,
}

#[derive(Debug, Clone, Default)]
pub struct Role {
    pub role_id: String,
    pub caption: String,
    pub powers: Vec<Power>,
}

impl Role {
    pub fn has_power(&self, power_id: &str) -> bool {
        self.powers.iter().any(|p| p.power_id == power_id)
    }

    /// only_has_powers: has all power_ids and none of anti_power_ids.
    pub fn only_has_powers(&self, power_ids: &[&str], anti_power_ids: &[&str]) -> bool {
        for p in &self.powers {
            if anti_power_ids.contains(&p.power_id.as_str()) {
                return false;
            }
        }
        power_ids
            .iter()
            .all(|id| self.powers.iter().any(|p| p.power_id == *id))
    }

    pub async fn select_from_id(&mut self, conn: Conn<'_>, role_id: &str) -> ArcResult<()> {
        self.role_id = role_id.to_string();
        let row: Option<(Option<String>,)> =
            sqlx::query_as("select caption from role where role_id = ?")
                .bind(&self.role_id)
                .fetch_optional(&mut **conn)
                .await?;
        let row = row.ok_or_else(|| {
            ArcError::no_data(format!("The role `{}` does not exist.", self.role_id)).api(-200)
        })?;
        self.caption = row.0.unwrap_or_default();
        Ok(())
    }

    pub async fn select_powers(&mut self, conn: Conn<'_>) -> ArcResult<()> {
        let rows: Vec<(String, Option<String>)> = sqlx::query_as(
            "select * from power where power_id in (select power_id from role_power where role_id=?)",
        )
        .bind(&self.role_id)
        .fetch_all(&mut **conn)
        .await?;
        self.powers = rows
            .into_iter()
            .map(|(power_id, caption)| Power {
                power_id,
                caption: caption.unwrap_or_default(),
            })
            .collect();
        Ok(())
    }
}

fn api_login_limiter() -> &'static ArcLimiter {
    static L: OnceLock<ArcLimiter> = OnceLock::new();
    L.get_or_init(|| ArcLimiter::new(&config().api_login_rate_limit, "api_login"))
}

/// APIUser login result.
pub struct APIUser {
    pub user_id: i64,
    pub api_token: String,
    pub role: Role,
}

impl APIUser {
    /// System role (master API_TOKEN holder).
    pub async fn system(conn: Conn<'_>) -> ArcResult<Self> {
        let mut role = Role {
            role_id: "system".into(),
            ..Default::default()
        };
        role.select_powers(conn).await?;
        Ok(Self {
            user_id: 0,
            api_token: String::new(),
            role,
        })
    }

    /// APIUser.select_user_id_from_api_token
    pub async fn from_api_token(conn: Conn<'_>, api_token: &str) -> ArcResult<i64> {
        let row: Option<(i64,)> = sqlx::query_as("select user_id from api_login where token = ?")
            .bind(api_token)
            .fetch_optional(&mut **conn)
            .await?;
        row.map(|r| r.0)
            .ok_or_else(|| ArcError::no_access("No token").api(-1))
    }

    /// APIUser.select_role_and_powers
    pub async fn role_of_user(conn: Conn<'_>, user_id: i64) -> ArcResult<Role> {
        let row: Option<(String,)> =
            sqlx::query_as("select role_id from user_role where user_id = ?")
                .bind(user_id)
                .fetch_optional(&mut **conn)
                .await?;
        let mut role = Role {
            role_id: row.map(|r| r.0).unwrap_or_else(|| "user".into()),
            ..Default::default()
        };
        role.select_powers(conn).await?;
        Ok(role)
    }

    /// APIUser.logout
    pub async fn logout(conn: Conn<'_>, user_id: i64) -> ArcResult<()> {
        sqlx::query("delete from api_login where user_id=?")
            .bind(user_id)
            .execute(&mut **conn)
            .await?;
        Ok(())
    }

    /// APIUser.login -> (user_id, token)
    pub async fn login(
        conn: Conn<'_>,
        name: &str,
        password: &str,
        ip: &str,
    ) -> ArcResult<(i64, String)> {
        if !api_login_limiter().hit(name) {
            return Err(ArcError::rate_limit(format!(
                "Too many login attempts of username {name}"
            ))
            .api(-205));
        }

        let row: Option<(i64, Option<String>)> =
            sqlx::query_as("select user_id, password from user where name = ?")
                .bind(name)
                .fetch_optional(&mut **conn)
                .await?;
        let (user_id, stored) = row.ok_or_else(|| {
            ArcError::no_data(format!("The user `{name}` does not exist."))
                .api(-201)
                .status(401)
        })?;
        let stored = stored.unwrap_or_default();
        if stored.is_empty() {
            return Err(ArcError::user_ban(format!(
                "The user `{user_id}` is banned."
            )));
        }
        if crate::core::user::hash_pwd(password) != stored {
            return Err(ArcError::no_access(format!(
                "The password of user `{user_id}` is incorrect."
            ))
            .api(-201)
            .status(401));
        }

        let now = now_millis();
        let mut input = format!("{user_id}{now}").into_bytes();
        input.extend_from_slice(&rand_bytes(8));
        let api_token = sha256_hex(&input);

        Self::logout(conn, user_id).await?;
        sqlx::query("insert into api_login values(?,?,?,?)")
            .bind(user_id)
            .bind(&api_token)
            .bind(now)
            .bind(ip)
            .execute(&mut **conn)
            .await?;
        Ok((user_id, api_token))
    }
}
