//! Purchases, ported from core/purchase.py.

use serde_json::{json, Map as JsonMap, Value};
use sqlx::{MySql, Transaction};

use crate::error::{ArcError, ArcResult};
use crate::util::now_millis;

use super::item::{Item, ItemType};
use super::user::UserInfo;

pub type Conn<'a> = &'a mut Transaction<'static, MySql>;

#[derive(Debug, Clone, Default)]
pub struct Purchase {
    pub purchase_name: String,
    pub price: i64,
    pub orig_price: i64,
    pub discount_from: i64,
    pub discount_to: i64,
    pub discount_reason: String,
    pub items: Vec<Item>,
}

fn to_int(v: Option<&Value>, default: i64) -> i64 {
    match v {
        None | Some(Value::Null) => default,
        Some(Value::String(s)) if s.is_empty() => default,
        Some(Value::String(s)) => s.parse().unwrap_or(default),
        Some(Value::Number(n)) => n.as_i64().unwrap_or(default),
        _ => default,
    }
}

impl Purchase {
    /// Purchase.from_dict
    pub fn from_dict(d: &Value) -> ArcResult<Self> {
        let purchase_name = d
            .get("name")
            .or_else(|| d.get("purchase_name"))
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| ArcError::input("purchase_name is required"))?
            .to_string();
        let orig_price = to_int(d.get("orig_price"), 0);
        let mut p = Self {
            purchase_name,
            price: to_int(d.get("price"), orig_price),
            orig_price,
            discount_from: to_int(d.get("discount_from"), -1),
            discount_to: to_int(d.get("discount_to"), -1),
            discount_reason: d
                .get("discount_reason")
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

    pub fn from_list(
        &mut self,
        l: &(
            String,
            Option<i64>,
            Option<i64>,
            Option<i64>,
            Option<i64>,
            Option<String>,
        ),
    ) {
        self.purchase_name = l.0.clone();
        self.price = l.1.unwrap_or(0);
        self.orig_price = l.2.unwrap_or(0);
        self.discount_from = l.3.unwrap_or(-1);
        self.discount_to = l.4.unwrap_or(-1);
        self.discount_reason = l.5.clone().unwrap_or_default();
    }

    /// Purchase.price_displayed (needs user for ticket discounts).
    pub async fn price_displayed(&self, conn: Conn<'_>, user: Option<&UserInfo>) -> ArcResult<i64> {
        if self.discount_from > 0 && self.discount_to > 0 {
            let now = now_millis();
            if self.discount_from <= now && now <= self.discount_to {
                let user = match user {
                    Some(u) => u,
                    None => return Ok(self.price),
                };
                if self.discount_reason == "anni5tix" {
                    let row: Option<(Option<i64>,)> = sqlx::query_as(
                        "select amount from user_item where user_id=? and item_id=? and type=?",
                    )
                    .bind(user.user_id)
                    .bind("anni5tix")
                    .bind("anni5tix")
                    .fetch_optional(&mut **conn)
                    .await?;
                    let amount = row.and_then(|r| r.0).unwrap_or(0);
                    if amount >= 1 {
                        return Ok(0);
                    }
                } else if self.discount_reason == "pick_ticket" {
                    let row: Option<(Option<i64>,)> = sqlx::query_as(
                        "select amount from user_item where user_id=? and item_id=? and type=?",
                    )
                    .bind(user.user_id)
                    .bind("pick_ticket")
                    .bind("pick_ticket")
                    .fetch_optional(&mut **conn)
                    .await?;
                    let amount = row.and_then(|r| r.0).unwrap_or(0);
                    if amount >= 1 {
                        return Ok(0);
                    }
                }
                return Ok(self.price);
            }
        }
        Ok(self.orig_price)
    }

    pub async fn to_dict(
        &self,
        conn: Conn<'_>,
        user: Option<&UserInfo>,
        has_items: bool,
        show_real_price: bool,
    ) -> ArcResult<Value> {
        let price = if show_real_price {
            self.price_displayed(conn, user).await?
        } else {
            self.price
        };
        let mut r = JsonMap::new();
        r.insert("name".into(), json!(self.purchase_name));
        r.insert("price".into(), json!(price));
        r.insert("orig_price".into(), json!(self.orig_price));
        if has_items {
            r.insert(
                "items".into(),
                json!(self
                    .items
                    .iter()
                    .map(|i| i.to_dict(true, true))
                    .collect::<Vec<_>>()),
            );
        }
        if self.discount_from > 0 && self.discount_to > 0 {
            r.insert("discount_from".into(), json!(self.discount_from));
            r.insert("discount_to".into(), json!(self.discount_to));
            if !show_real_price
                || ((self.discount_reason == "anni5tix" || self.discount_reason == "pick_ticket")
                    && price == 0)
            {
                r.insert("discount_reason".into(), json!(self.discount_reason));
            }
        }
        Ok(Value::Object(r))
    }

    pub async fn select_exists(&self, conn: Conn<'_>) -> ArcResult<bool> {
        let r: (i64,) =
            sqlx::query_as("select exists(select * from purchase where purchase_name=?)")
                .bind(&self.purchase_name)
                .fetch_one(&mut **conn)
                .await?;
        Ok(r.0 == 1)
    }

    pub async fn select(&mut self, conn: Conn<'_>) -> ArcResult<()> {
        let row: Option<(
            String,
            Option<i64>,
            Option<i64>,
            Option<i64>,
            Option<i64>,
            Option<String>,
        )> = sqlx::query_as("select * from purchase where purchase_name=?")
            .bind(&self.purchase_name)
            .fetch_optional(&mut **conn)
            .await?;
        let row = row.ok_or_else(|| {
            ArcError::no_data(format!("Purchase `{}` does not exist.", self.purchase_name))
                .with_code(501)
        })?;
        self.from_list(&row);
        self.select_items(conn).await?;
        Ok(())
    }

    pub async fn select_items(&mut self, conn: Conn<'_>) -> ArcResult<()> {
        let rows: Vec<(String, String, Option<i64>)> =
            sqlx::query_as("select item_id, type, amount from purchase_item where purchase_name=?")
                .bind(&self.purchase_name)
                .fetch_all(&mut **conn)
                .await?;
        let mut items = Vec::new();
        let mut first: Option<Item> = None;
        for (item_id, item_type, amount) in rows {
            let item = Item {
                item_type: ItemType::from_str(&item_type)?,
                item_id: item_id.clone(),
                amount: amount.unwrap_or(1),
                is_available: true,
            };
            if item_id == self.purchase_name {
                first = Some(item); // pack item first (client requires order)
            } else {
                items.push(item);
            }
        }
        if let Some(f) = first {
            items.insert(0, f);
        }
        self.items = items;
        Ok(())
    }

    pub async fn insert(&self, conn: Conn<'_>) -> ArcResult<()> {
        sqlx::query("insert into purchase values(?,?,?,?,?,?)")
            .bind(&self.purchase_name)
            .bind(self.price)
            .bind(self.orig_price)
            .bind(self.discount_from)
            .bind(self.discount_to)
            .bind(&self.discount_reason)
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
            sqlx::query("INSERT IGNORE INTO purchase_item values(?,?,?,?)")
                .bind(&self.purchase_name)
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
        sqlx::query("delete from purchase_item where purchase_name=?")
            .bind(&self.purchase_name)
            .execute(&mut **conn)
            .await?;
        sqlx::query("delete from purchase where purchase_name=?")
            .bind(&self.purchase_name)
            .execute(&mut **conn)
            .await?;
        Ok(())
    }

    pub async fn update(&self, conn: Conn<'_>) -> ArcResult<()> {
        sqlx::query(
            "update purchase set price=?, orig_price=?, discount_from=?, discount_to=?, discount_reason=? where purchase_name=?",
        )
        .bind(self.price)
        .bind(self.orig_price)
        .bind(self.discount_from)
        .bind(self.discount_to)
        .bind(&self.discount_reason)
        .bind(&self.purchase_name)
        .execute(&mut **conn)
        .await?;
        Ok(())
    }

    /// Purchase.buy
    pub async fn buy(&self, conn: Conn<'_>, user: &mut UserInfo) -> ArcResult<()> {
        sqlx::query("update user set user_id=user_id where user_id=?")
            .bind(user.user_id)
            .execute(&mut **conn)
            .await?;
        // re-read ticket
        let row: Option<(Option<i64>,)> = sqlx::query_as("select ticket from user where user_id=?")
            .bind(user.user_id)
            .fetch_optional(&mut **conn)
            .await?;
        user.ticket = row.and_then(|r| r.0).unwrap_or(0);
        let price_used = self.price_displayed(conn, Some(user)).await?;

        if user.ticket < price_used {
            return Err(
                ArcError::ticket_not_enough("The user does not have enough memories.")
                    .with_code(-6),
            );
        }

        let now = now_millis();
        let in_discount_window = self.discount_from <= now && now <= self.discount_to;
        let free_price = self.orig_price == 0 || (self.price == 0 && in_discount_window);
        if !free_price {
            if price_used == 0 {
                let reason_type = ItemType::from_str(&self.discount_reason)?;
                let discount_item = Item {
                    item_type: reason_type,
                    item_id: self.discount_reason.clone(),
                    amount: -1,
                    is_available: true,
                };
                discount_item.user_claim(conn, user.user_id).await?;
            } else {
                user.ticket -= price_used;
                sqlx::query("update user set ticket=? where user_id=?")
                    .bind(user.ticket)
                    .bind(user.user_id)
                    .execute(&mut **conn)
                    .await?;
            }
        }

        for i in &self.items {
            i.user_claim(conn, user.user_id).await?;
        }
        Ok(())
    }
}

pub struct PurchaseList;

impl PurchaseList {
    pub async fn select_from_type(conn: Conn<'_>, item_type: &str) -> ArcResult<Vec<Purchase>> {
        let rows: Vec<(String,)> =
            sqlx::query_as("select purchase_name from purchase_item where type = ?")
                .bind(item_type)
                .fetch_all(&mut **conn)
                .await?;
        let mut purchases = Vec::new();
        for (name,) in rows {
            let mut p = Purchase {
                purchase_name: name,
                ..Default::default()
            };
            p.select(conn).await?;
            purchases.push(p);
        }
        Ok(purchases)
    }
}

// ---- database init helpers ----

/// Insert a purchase from packs.json/singles.json (includes items).
pub async fn insert_purchase_from_dict(conn: Conn<'_>, d: &Value) -> ArcResult<()> {
    let p = Purchase::from_dict(d)?;
    p.insert_all(conn).await
}

/// INSERT IGNORE items for an existing purchase (upgrade sync).
pub async fn insert_purchase_items(conn: Conn<'_>, _name: &str, d: &Value) -> ArcResult<()> {
    let p = Purchase::from_dict(d)?;
    p.insert_items(conn).await
}
