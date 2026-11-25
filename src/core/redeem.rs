//! Redeem codes, ported from core/redeem.py.

use serde_json::{json, Map as JsonMap, Value};
use sqlx::{MySql, Transaction};

use crate::error::{ArcError, ArcResult};

use super::item::{Item, ItemType};

pub type Conn<'a> = &'a mut Transaction<'static, MySql>;

#[derive(Debug, Clone, Default)]
pub struct Redeem {
    pub code: String,
    pub redeem_type: i64,
    pub items: Vec<Item>,
}

impl Redeem {
    pub fn to_dict(&self, has_items: bool) -> Value {
        let mut r = JsonMap::new();
        r.insert("code".into(), json!(self.code));
        r.insert("type".into(), json!(self.redeem_type));
        if has_items {
            r.insert(
                "items".into(),
                json!(self
                    .items
                    .iter()
                    .map(|i| i.to_dict(false, true))
                    .collect::<Vec<_>>()),
            );
        }
        Value::Object(r)
    }

    pub fn from_dict(d: &Value) -> ArcResult<Self> {
        let code = d
            .get("code")
            .map(|v| match v {
                Value::String(s) => s.clone(),
                Value::Number(n) => n.to_string(),
                _ => String::new(),
            })
            .filter(|s| !s.is_empty())
            .ok_or_else(|| ArcError::input("code is required"))?;
        let redeem_type = d
            .get("type")
            .or_else(|| d.get("redeem_type"))
            .and_then(|v| match v {
                Value::Number(n) => n.as_i64(),
                Value::String(s) => s.parse().ok(),
                _ => None,
            })
            .unwrap_or(0);
        let mut r = Self {
            code,
            redeem_type,
            items: Vec::new(),
        };
        if let Some(items) = d.get("items").and_then(|v| v.as_array()) {
            for i in items {
                r.items.push(Item::from_dict(i)?);
            }
        }
        Ok(r)
    }

    pub fn from_list(&mut self, l: &(String, Option<i64>)) {
        self.code = l.0.clone();
        self.redeem_type = l.1.unwrap_or(0);
    }

    pub async fn select_exists(&self, conn: Conn<'_>) -> ArcResult<bool> {
        let r: (i64,) = sqlx::query_as("select exists(select * from redeem where code=?)")
            .bind(&self.code)
            .fetch_one(&mut **conn)
            .await?;
        Ok(r.0 == 1)
    }

    pub async fn select(&mut self, conn: Conn<'_>) -> ArcResult<()> {
        let row: Option<(String, Option<i64>)> =
            sqlx::query_as("select * from redeem where code=?")
                .bind(&self.code)
                .fetch_optional(&mut **conn)
                .await?;
        let row = row.ok_or_else(|| {
            ArcError::no_data(format!("The redeem `{}` does not exist.", self.code)).with_code(504)
        })?;
        self.from_list(&row);
        Ok(())
    }

    pub async fn select_items(&mut self, conn: Conn<'_>) -> ArcResult<()> {
        let rows: Vec<(String, String, String, Option<i64>)> =
            sqlx::query_as("select * from redeem_item where code=?")
                .bind(&self.code)
                .fetch_all(&mut **conn)
                .await?;
        self.items = rows
            .into_iter()
            .map(|(_, item_id, item_type, amount)| {
                Ok(Item {
                    item_type: ItemType::from_str(&item_type)?,
                    item_id,
                    amount: amount.unwrap_or(1),
                    is_available: true,
                })
            })
            .collect::<ArcResult<Vec<_>>>()?;
        Ok(())
    }

    pub async fn insert(&self, conn: Conn<'_>) -> ArcResult<()> {
        sqlx::query("insert into redeem values(?,?)")
            .bind(&self.code)
            .bind(self.redeem_type)
            .execute(&mut **conn)
            .await?;
        Ok(())
    }

    pub async fn insert_items(&self, conn: Conn<'_>) -> ArcResult<()> {
        for i in &self.items {
            i.insert(conn, true).await?;
            sqlx::query("insert into redeem_item values(?,?,?,?)")
                .bind(&self.code)
                .bind(&i.item_id)
                .bind(i.item_type.as_str())
                .bind(i.amount)
                .execute(&mut **conn)
                .await?;
        }
        Ok(())
    }

    pub async fn insert_all(&self, conn: Conn<'_>) -> ArcResult<()> {
        self.insert(conn).await?;
        self.insert_items(conn).await
    }

    pub async fn delete_all(&self, conn: Conn<'_>) -> ArcResult<()> {
        sqlx::query("delete from redeem_item where code=?")
            .bind(&self.code)
            .execute(&mut **conn)
            .await?;
        sqlx::query("delete from redeem where code=?")
            .bind(&self.code)
            .execute(&mut **conn)
            .await?;
        Ok(())
    }

    pub async fn update(&self, conn: Conn<'_>) -> ArcResult<()> {
        sqlx::query("update redeem set type=? where code=?")
            .bind(self.redeem_type)
            .bind(&self.code)
            .execute(&mut **conn)
            .await?;
        Ok(())
    }

    /// is_available (UserRedeem) — false when already used.
    async fn is_available(&mut self, conn: Conn<'_>, user_id: i64) -> ArcResult<bool> {
        if self.redeem_type == 0 {
            // one-time global
            let r: (i64,) = sqlx::query_as("select exists(select * from user_redeem where code=?)")
                .bind(&self.code)
                .fetch_one(&mut **conn)
                .await?;
            if r.0 == 1 {
                return Ok(false);
            }
        } else if self.redeem_type == 1 {
            // one per player
            let r: (i64,) = sqlx::query_as(
                "select exists(select * from user_redeem where code=? and user_id=?)",
            )
            .bind(&self.code)
            .bind(user_id)
            .fetch_one(&mut **conn)
            .await?;
            if r.0 == 1 {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// UserRedeem.claim_user_redeem -> claimed fragment amount.
    pub async fn claim_user_redeem(&mut self, conn: Conn<'_>, user_id: i64) -> ArcResult<i64> {
        if self.redeem_type == 0 && self.items.is_empty() {
            self.select(conn).await?;
        }
        if !self.is_available(conn, user_id).await? {
            let mut err = ArcError::redeem_unavailable(format!(
                "The redeem `{}` is unavailable.",
                self.code
            ));
            // RedeemUnavailable(msg, 506) for per-player codes in the original.
            if self.redeem_type == 1 {
                err = err.with_code(506);
            }
            return Err(err);
        }
        if self.items.is_empty() {
            self.select_items(conn).await?;
        }

        sqlx::query("insert into user_redeem values(?,?)")
            .bind(user_id)
            .bind(&self.code)
            .execute(&mut **conn)
            .await?;

        let mut fragment = 0i64;
        for i in &self.items {
            if i.item_type == ItemType::Fragment {
                fragment += i.amount;
            } else {
                i.user_claim(conn, user_id).await?;
            }
        }
        Ok(fragment)
    }
}
