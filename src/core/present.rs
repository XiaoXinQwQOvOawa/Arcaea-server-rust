//! Presents (login rewards), ported from core/present.py.

use serde_json::{json, Map as JsonMap, Value};
use sqlx::{MySql, Transaction};

use crate::error::{ArcError, ArcResult};
use crate::util::now_millis;

use super::item::Item;

pub type Conn<'a> = &'a mut Transaction<'static, MySql>;

#[derive(Debug, Clone, Default)]
pub struct Present {
    pub present_id: String,
    pub expire_ts: i64,
    pub description: String,
    pub items: Vec<Item>,
}

impl Present {
    pub fn is_expired(&self) -> bool {
        self.expire_ts < now_millis()
    }

    pub fn to_dict(&self, has_items: bool) -> Value {
        let mut r = JsonMap::new();
        r.insert("present_id".into(), json!(self.present_id));
        r.insert("expire_ts".into(), json!(self.expire_ts));
        r.insert("description".into(), json!(self.description));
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
        let mut p = Self {
            present_id: d
                .get("present_id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| ArcError::input("present_id is required"))?
                .to_string(),
            expire_ts: d.get("expire_ts").and_then(|v| v.as_i64()).unwrap_or(0),
            description: d
                .get("description")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            items: Vec::new(),
        };
        if let Some(items) = d.get("items").and_then(|v| v.as_array()) {
            for i in items {
                p.items.push(Item::from_dict(i)?);
            }
        }
        Ok(p)
    }

    pub fn from_list(&mut self, l: &(String, Option<i64>, Option<String>)) {
        self.present_id = l.0.clone();
        self.expire_ts = l.1.unwrap_or(0);
        self.description = l.2.clone().unwrap_or_default();
    }

    pub async fn select_exists(&self, conn: Conn<'_>) -> ArcResult<bool> {
        let r: (i64,) = sqlx::query_as("select exists(select * from present where present_id=?)")
            .bind(&self.present_id)
            .fetch_one(&mut **conn)
            .await?;
        Ok(r.0 == 1)
    }

    pub async fn select(&mut self, conn: Conn<'_>) -> ArcResult<()> {
        let row: Option<(String, Option<i64>, Option<String>)> =
            sqlx::query_as("select * from present where present_id=?")
                .bind(&self.present_id)
                .fetch_optional(&mut **conn)
                .await?;
        let row = row.ok_or_else(|| {
            ArcError::no_data(format!("The present `{}` does not exist.", self.present_id))
        })?;
        self.from_list(&row);
        Ok(())
    }

    pub async fn select_items(&mut self, conn: Conn<'_>) -> ArcResult<()> {
        let rows: Vec<(String, String, String, Option<i64>)> =
            sqlx::query_as("select * from present_item where present_id=?")
                .bind(&self.present_id)
                .fetch_all(&mut **conn)
                .await?;
        self.items = rows
            .into_iter()
            .map(|(_, item_id, item_type, amount)| {
                Ok(Item {
                    item_type: super::item::ItemType::from_str(&item_type)?,
                    item_id,
                    amount: amount.unwrap_or(1),
                    is_available: true,
                })
            })
            .collect::<ArcResult<Vec<_>>>()?;
        Ok(())
    }

    pub async fn insert(&self, conn: Conn<'_>) -> ArcResult<()> {
        sqlx::query("insert into present values(?,?,?)")
            .bind(&self.present_id)
            .bind(self.expire_ts)
            .bind(&self.description)
            .execute(&mut **conn)
            .await?;
        Ok(())
    }

    pub async fn insert_items(&self, conn: Conn<'_>) -> ArcResult<()> {
        for i in &self.items {
            sqlx::query("INSERT IGNORE INTO item values(?,?,?)")
                .bind(&i.item_id)
                .bind(i.item_type.as_str())
                .bind(if i.is_available { 1 } else { 0 })
                .execute(&mut **conn)
                .await?;
            sqlx::query("INSERT IGNORE INTO present_item values(?,?,?,?)")
                .bind(&self.present_id)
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
        sqlx::query("delete from present_item where present_id=?")
            .bind(&self.present_id)
            .execute(&mut **conn)
            .await?;
        sqlx::query("delete from present where present_id=?")
            .bind(&self.present_id)
            .execute(&mut **conn)
            .await?;
        Ok(())
    }

    pub async fn update(&self, conn: Conn<'_>) -> ArcResult<()> {
        sqlx::query("update present set expire_ts=?, description=? where present_id=?")
            .bind(self.expire_ts)
            .bind(&self.description)
            .bind(&self.present_id)
            .execute(&mut **conn)
            .await?;
        Ok(())
    }
}

/// UserPresent.claim_user_present
pub async fn claim_user_present(conn: Conn<'_>, user_id: i64, present_id: &str) -> ArcResult<()> {
    let mut p = Present {
        present_id: present_id.to_string(),
        ..Default::default()
    };
    p.select(conn).await?;
    p.select_items(conn).await?;

    let exists: (i64,) = sqlx::query_as(
        "select exists(select * from user_present where user_id=? and present_id=?)",
    )
    .bind(user_id)
    .bind(&p.present_id)
    .fetch_one(&mut **conn)
    .await?;
    if exists.0 == 0 {
        return Err(ArcError::no_data(format!(
            "The present `{}` for the user `{user_id}` does not exist.",
            p.present_id
        )));
    }

    sqlx::query("delete from user_present where user_id=? and present_id=?")
        .bind(user_id)
        .bind(&p.present_id)
        .execute(&mut **conn)
        .await?;

    if p.is_expired() {
        return Err(ArcError::new(format!(
            "The present `{}` has expired.",
            p.present_id
        )));
    }

    for i in &p.items {
        i.user_claim(conn, user_id).await?;
    }
    Ok(())
}

/// UserPresentList.select_user_presents -> dict list (non-expired only).
pub async fn select_user_presents(conn: Conn<'_>, user_id: i64) -> ArcResult<Vec<Value>> {
    let rows: Vec<(String, Option<i64>, Option<String>)> = sqlx::query_as(
        "select * from present where present_id in (select present_id from user_present where user_id=?)",
    )
    .bind(user_id)
    .fetch_all(&mut **conn)
    .await?;
    let mut out = Vec::new();
    for row in rows {
        let mut p = Present::default();
        p.from_list(&row);
        if !p.is_expired() {
            p.select_items(conn).await?;
            out.push(p.to_dict(true));
        }
    }
    Ok(out)
}
