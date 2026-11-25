//! Items, ported from core/item.py.
//!
//! Python models items as a class hierarchy where the only behavioral
//! differences are `user_claim_item` (and a few exotic behaviors). In Rust we
//! keep one `Item` struct plus an `ItemType` enum, with the claim logic
//! centralized in `Item::user_claim`.

use serde_json::{json, Value};
use sqlx::{MySql, Transaction};

use crate::error::{ArcError, ArcResult};
use crate::util::now_millis;

pub type Conn<'a> = &'a mut Transaction<'static, MySql>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemType {
    Core,
    Character,
    Memory,
    Anni5tix,
    PickTicket,
    WorldSong,
    WorldUnlock,
    Single,
    Pack,
    Fragment,
    ProgBoost300,
    Stamina6,
    Stamina,
    CourseBanner,
    OnlineBanner,
}

impl ItemType {
    pub fn as_str(&self) -> &'static str {
        match self {
            ItemType::Core => "core",
            ItemType::Character => "character",
            ItemType::Memory => "memory",
            ItemType::Anni5tix => "anni5tix",
            ItemType::PickTicket => "pick_ticket",
            ItemType::WorldSong => "world_song",
            ItemType::WorldUnlock => "world_unlock",
            ItemType::Single => "single",
            ItemType::Pack => "pack",
            ItemType::Fragment => "fragment",
            ItemType::ProgBoost300 => "prog_boost_300",
            ItemType::Stamina6 => "stamina6",
            ItemType::Stamina => "stamina",
            ItemType::CourseBanner => "course_banner",
            ItemType::OnlineBanner => "online_banner",
        }
    }

    pub fn from_str(s: &str) -> ArcResult<Self> {
        Ok(match s {
            "core" => ItemType::Core,
            "character" => ItemType::Character,
            "memory" => ItemType::Memory,
            "anni5tix" => ItemType::Anni5tix,
            "pick_ticket" => ItemType::PickTicket,
            "world_song" => ItemType::WorldSong,
            "world_unlock" => ItemType::WorldUnlock,
            "single" => ItemType::Single,
            "pack" => ItemType::Pack,
            "fragment" => ItemType::Fragment,
            "prog_boost_300" => ItemType::ProgBoost300,
            "stamina6" => ItemType::Stamina6,
            "stamina" => ItemType::Stamina,
            "course_banner" => ItemType::CourseBanner,
            "online_banner" => ItemType::OnlineBanner,
            _ => return Err(ArcError::input(format!("The item type `{s}` is invalid.")).api(-120)),
        })
    }
}

#[derive(Debug, Clone)]
pub struct Item {
    pub item_type: ItemType,
    pub item_id: String,
    pub amount: i64,
    pub is_available: bool,
}

impl Item {
    /// ItemFactory.from_dict. Note: character_id conversion is not done here,
    /// to serve world-mode map item dicts (Python keeps item_id as str there).
    pub fn from_dict(d: &Value) -> ArcResult<Self> {
        let type_str = d
            .get("item_type")
            .or_else(|| d.get("type"))
            .and_then(|v| v.as_str())
            .ok_or_else(|| ArcError::input("The dict of item is wrong."))?;
        let item_type = ItemType::from_str(type_str)?;
        let item_id = d
            .get("item_id")
            .or_else(|| d.get("id"))
            .map(|v| match v {
                Value::String(s) => s.clone(),
                Value::Number(n) => n.to_string(),
                _ => type_str.to_string(),
            })
            .unwrap_or_else(|| type_str.to_string());
        let amount = d.get("amount").and_then(|v| v.as_i64()).unwrap_or(1);
        let is_available = d
            .get("is_available")
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        Ok(Self {
            item_type,
            item_id,
            amount,
            is_available,
        })
    }

    /// ItemFactory.from_str (course rewards parse).
    pub fn from_str(s: &str) -> ArcResult<Self> {
        if let Some(rest) = s.strip_prefix("fragment") {
            let amount: i64 = rest
                .parse()
                .map_err(|_| ArcError::input("The string of item is wrong."))?;
            return Ok(Self {
                item_type: ItemType::Fragment,
                item_id: "fragment".into(),
                amount,
                is_available: true,
            });
        }
        if let Some(rest) = s.strip_prefix("core") {
            // e.g. core_generic_5 => type core, id core_generic, amount 5
            let parts: Vec<&str> = s.split('_').collect();
            if parts.len() < 3 {
                return Err(ArcError::input("The string of item is wrong."));
            }
            let amount: i64 = parts[parts.len() - 1]
                .parse()
                .map_err(|_| ArcError::input("The string of item is wrong."))?;
            let item_id = format!("{}_{}", parts[0], parts[1]);
            let _ = rest;
            return Ok(Self {
                item_type: ItemType::Core,
                item_id,
                amount,
                is_available: true,
            });
        }
        if s.starts_with("course_banner") {
            return Ok(Self {
                item_type: ItemType::CourseBanner,
                item_id: s.to_string(),
                amount: 1,
                is_available: true,
            });
        }
        if s.starts_with("online_banner") {
            return Ok(Self {
                item_type: ItemType::OnlineBanner,
                item_id: s.to_string(),
                amount: 1,
                is_available: true,
            });
        }
        Err(ArcError::input("The string of item is wrong."))
    }

    /// Python item `__str__` for course reward strings:
    /// Fragment -> `fragment{amount}`, ItemCore -> `{id}_{amount}`,
    /// banners -> item id.
    pub fn display_str(&self) -> String {
        match self.item_type {
            ItemType::Fragment => format!("fragment{}", self.amount),
            ItemType::Core => format!("{}_{}", self.item_id, self.amount),
            _ => self.item_id.clone(),
        }
    }

    pub fn to_dict(&self, has_is_available: bool, has_amount: bool) -> Value {
        let mut r = json!({
            "id": self.item_id,
            "type": self.item_type.as_str(),
        });
        if has_amount {
            r["amount"] = json!(self.amount);
        }
        if has_is_available {
            r["is_available"] = json!(self.is_available);
        }
        r
    }

    pub async fn select_exists(&self, conn: Conn<'_>) -> ArcResult<bool> {
        let r: (i64,) =
            sqlx::query_as("select exists(select * from item where item_id=? and type=?)")
                .bind(&self.item_id)
                .bind(self.item_type.as_str())
                .fetch_one(&mut **conn)
                .await?;
        Ok(r.0 == 1)
    }

    pub async fn insert(&self, conn: Conn<'_>, ignore: bool) -> ArcResult<()> {
        let sql = if ignore {
            "insert ignore into item values(?,?,?)"
        } else {
            "insert into item values(?,?,?)"
        };
        sqlx::query(sql)
            .bind(&self.item_id)
            .bind(self.item_type.as_str())
            .bind(if self.is_available { 1 } else { 0 })
            .execute(&mut **conn)
            .await?;
        Ok(())
    }

    pub async fn delete(&self, conn: Conn<'_>) -> ArcResult<()> {
        sqlx::query("delete from item where item_id=? and type=?")
            .bind(&self.item_id)
            .bind(self.item_type.as_str())
            .execute(&mut **conn)
            .await?;
        Ok(())
    }

    pub async fn update(&self, conn: Conn<'_>) -> ArcResult<()> {
        sqlx::query("update item set is_available=? where item_id=? and type=?")
            .bind(if self.is_available { 1 } else { 0 })
            .bind(&self.item_id)
            .bind(self.item_type.as_str())
            .execute(&mut **conn)
            .await?;
        Ok(())
    }

    pub async fn select(&mut self, conn: Conn<'_>) -> ArcResult<()> {
        let row: Option<(i64,)> =
            sqlx::query_as("select is_available from item where item_id=? and type=?")
                .bind(&self.item_id)
                .bind(self.item_type.as_str())
                .fetch_optional(&mut **conn)
                .await?;
        match row {
            Some((v,)) => {
                self.is_available = v == 1;
                Ok(())
            }
            None => Err(ArcError::no_data(format!(
                "No such item `{}`: `{}`",
                self.item_type.as_str(),
                self.item_id
            ))
            .api(-121)),
        }
    }

    /// select_user_item: read the amount the user owns.
    pub async fn select_user_item(&mut self, conn: Conn<'_>, user_id: i64) -> ArcResult<()> {
        let row: Option<(Option<i64>,)> =
            sqlx::query_as("select amount from user_item where user_id=? and item_id=? and type=?")
                .bind(user_id)
                .bind(&self.item_id)
                .bind(self.item_type.as_str())
                .fetch_optional(&mut **conn)
                .await?;
        self.amount = match row {
            Some((Some(a),)) => a,
            Some((None,)) => 1,
            None => 0,
        };
        Ok(())
    }

    /// user_claim_item: dispatch on type (NormalItem / PositiveItem / special).
    pub async fn user_claim(&self, conn: Conn<'_>, user_id: i64) -> ArcResult<()> {
        match self.item_type {
            // PositiveItem: add/sub amount with not-enough check
            ItemType::Core | ItemType::Anni5tix | ItemType::PickTicket => {
                self.claim_positive(conn, user_id).await
            }
            // NormalItem: insert once
            ItemType::WorldSong
            | ItemType::WorldUnlock
            | ItemType::Single
            | ItemType::Pack
            | ItemType::CourseBanner
            | ItemType::OnlineBanner => self.claim_normal(conn, user_id).await,
            // Character
            ItemType::Character => self.claim_character(conn, user_id).await,
            // Memory: ticket adjust
            ItemType::Memory => {
                let row: Option<(Option<i64>,)> =
                    sqlx::query_as("select ticket from user where user_id=?")
                        .bind(user_id)
                        .fetch_optional(&mut **conn)
                        .await?;
                match row {
                    Some((ticket,)) => {
                        sqlx::query("update user set ticket=? where user_id=?")
                            .bind(ticket.unwrap_or(0) + self.amount)
                            .bind(user_id)
                            .execute(&mut **conn)
                            .await?;
                        Ok(())
                    }
                    None => Err(ArcError::no_data("The ticket of the user is null.")),
                }
            }
            // Fragment: no-op
            ItemType::Fragment => Ok(()),
            // ProgBoost: set prog_boost=300
            ItemType::ProgBoost300 => {
                sqlx::query("update user set prog_boost=300 where user_id=?")
                    .bind(user_id)
                    .execute(&mut **conn)
                    .await?;
                Ok(())
            }
            // Stamina6: +6 stamina, clear world lock
            ItemType::Stamina6 => {
                crate::core::user::update_stamina_offset(conn, user_id, 6).await?;
                sqlx::query("update user set world_mode_locked_end_ts = -1 where user_id=?")
                    .bind(user_id)
                    .execute(&mut **conn)
                    .await?;
                Ok(())
            }
            // Stamina: +amount stamina
            ItemType::Stamina => {
                crate::core::user::update_stamina_offset(conn, user_id, self.amount).await?;
                Ok(())
            }
        }
    }

    async fn claim_positive(&self, conn: Conn<'_>, user_id: i64) -> ArcResult<()> {
        let row: Option<(Option<i64>,)> =
            sqlx::query_as("select amount from user_item where user_id=? and item_id=? and type=?")
                .bind(user_id)
                .bind(&self.item_id)
                .bind(self.item_type.as_str())
                .fetch_optional(&mut **conn)
                .await?;
        match row {
            Some((current,)) => {
                let current = current.unwrap_or(0);
                if current + self.amount < 0 {
                    return Err(ArcError::item_not_enough(format!(
                        "The user does not have enough `{}`.",
                        self.item_id
                    )));
                }
                sqlx::query(
                    "update user_item set amount=? where user_id=? and item_id=? and type=?",
                )
                .bind(current + self.amount)
                .bind(user_id)
                .bind(&self.item_id)
                .bind(self.item_type.as_str())
                .execute(&mut **conn)
                .await?;
                Ok(())
            }
            None => {
                if self.amount < 0 {
                    return Err(ArcError::input(format!(
                        "The amount of `{}` is wrong.",
                        self.item_id
                    )));
                }
                sqlx::query("insert into user_item values(?,?,?,?)")
                    .bind(user_id)
                    .bind(&self.item_id)
                    .bind(self.item_type.as_str())
                    .bind(self.amount)
                    .execute(&mut **conn)
                    .await?;
                Ok(())
            }
        }
    }

    async fn claim_normal(&self, conn: Conn<'_>, user_id: i64) -> ArcResult<()> {
        if !self.is_available {
            let row: Option<(i64,)> =
                sqlx::query_as("select is_available from item where item_id=? and type=?")
                    .bind(&self.item_id)
                    .bind(self.item_type.as_str())
                    .fetch_optional(&mut **conn)
                    .await?;
            match row {
                Some((v,)) => {
                    if v == 0 {
                        return Err(ArcError::item_unavailable("The item is unavailable."));
                    }
                }
                None => return Err(ArcError::no_data("No item data.")),
            }
        }
        let exists: (i64,) = sqlx::query_as(
            "select exists(select * from user_item where user_id=? and item_id=? and type=?)",
        )
        .bind(user_id)
        .bind(&self.item_id)
        .bind(self.item_type.as_str())
        .fetch_one(&mut **conn)
        .await?;
        if exists.0 == 0 {
            sqlx::query("insert into user_item values(?,?,?,1)")
                .bind(user_id)
                .bind(&self.item_id)
                .bind(self.item_type.as_str())
                .execute(&mut **conn)
                .await?;
        }
        Ok(())
    }

    async fn claim_character(&self, conn: Conn<'_>, user_id: i64) -> ArcResult<()> {
        // item_id may be a numeric string or a character name.
        let character_id = match self.item_id.parse::<i64>() {
            Ok(n) => n,
            Err(_) => {
                let row: Option<(i64,)> =
                    sqlx::query_as("select character_id from characters where name=?")
                        .bind(&self.item_id)
                        .fetch_optional(&mut **conn)
                        .await?;
                row.map(|r| r.0)
                    .ok_or_else(|| ArcError::no_data(format!("No character `{}`.", self.item_id)))?
            }
        };
        let exists: (i64,) = sqlx::query_as(
            "select exists(select * from user_char where user_id=? and character_id=?)",
        )
        .bind(user_id)
        .bind(character_id)
        .fetch_one(&mut **conn)
        .await?;
        if exists.0 == 0 {
            sqlx::query("insert into user_char values(?,?,1,0,0,0,0)")
                .bind(user_id)
                .bind(character_id)
                .execute(&mut **conn)
                .await?;
        }
        Ok(())
    }
}

/// UserItemList.select_from_type: returns the list of items of a type the user owns.
/// Returns (item_id, amount) pairs; full_unlock handling is done by callers
/// via `full_unlock_item_ids` (since it needs separate user flags).
pub async fn select_user_items_of_type(
    conn: Conn<'_>,
    user_id: i64,
    item_type: &str,
) -> ArcResult<Vec<(String, i64)>> {
    let rows: Vec<(String, Option<i64>)> =
        sqlx::query_as("select item_id, amount from user_item where type = ? and user_id = ?")
            .bind(item_type)
            .bind(user_id)
            .fetch_all(&mut **conn)
            .await?;
    Ok(rows
        .into_iter()
        .map(|(id, amount)| (id, amount.unwrap_or(1)))
        .collect())
}

/// When full unlock is on: list all item ids of a type from the item table.
pub async fn select_all_items_of_type(conn: Conn<'_>, item_type: &str) -> ArcResult<Vec<String>> {
    let rows: Vec<(String,)> = sqlx::query_as("select item_id from item where type=?")
        .bind(item_type)
        .fetch_all(&mut **conn)
        .await?;
    Ok(rows.into_iter().map(|r| r.0).collect())
}

/// World song full unlock without map variant
/// (UserItemList._select_world_song_without_map).
pub async fn select_world_songs_without_map(
    conn: Conn<'_>,
    user_id: i64,
) -> ArcResult<Vec<(String, i64)>> {
    let all = select_all_items_of_type(conn, "world_song").await?;
    let owned = select_user_items_of_type(conn, user_id, "world_song").await?;
    let owned_set: std::collections::HashSet<String> = owned.into_iter().map(|x| x.0).collect();
    let rewards = crate::core::world::map_parser_world_song_rewards();
    Ok(all
        .into_iter()
        .filter(|id| !rewards.contains(id) || owned_set.contains(id))
        .map(|id| (id, 1))
        .collect())
}

// ---- CollectionItemMixin as free functions ----

/// add_items for collections (purchase_item / present_item / redeem_item).
pub async fn collection_add_items(
    conn: Conn<'_>,
    table: &str,
    _pk: &str,
    collection_id: &str,
    existing: &[(String, String)], // (item_id, type)
    items: &[Item],
) -> ArcResult<()> {
    for i in items {
        if !i.select_exists(conn).await? {
            return Err(ArcError::no_data(format!(
                "No such item `{}`: `{}`",
                i.item_type.as_str(),
                i.item_id
            ))
            .api(-121));
        }
        if existing
            .iter()
            .any(|(id, t)| *id == i.item_id && t == i.item_type.as_str())
        {
            return Err(ArcError::data_exist(format!(
                "Item `{}`: `{}` already exists in collection `{}`",
                i.item_type.as_str(),
                i.item_id,
                collection_id
            ))
            .api(-123));
        }
    }
    for i in items {
        let __sql1 = format!("insert into {table} values (?, ?, ?, ?)");
        sqlx::query(&__sql1)
            .bind(collection_id)
            .bind(&i.item_id)
            .bind(i.item_type.as_str())
            .bind(i.amount)
            .execute(&mut **conn)
            .await?;
    }
    Ok(())
}

pub async fn collection_remove_items(
    conn: Conn<'_>,
    table: &str,
    pk: &str,
    collection_id: &str,
    existing: &[(String, String)],
    items: &[Item],
) -> ArcResult<()> {
    for i in items {
        if !existing
            .iter()
            .any(|(id, t)| *id == i.item_id && t == i.item_type.as_str())
        {
            return Err(ArcError::no_data(format!(
                "No such item `{}`: `{}` in collection `{}`",
                i.item_type.as_str(),
                i.item_id,
                collection_id
            ))
            .api(-124));
        }
    }
    for i in items {
        let __sql2 = format!("delete from {table} where {pk}=? and item_id=? and type=?");
        sqlx::query(&__sql2)
            .bind(collection_id)
            .bind(&i.item_id)
            .bind(i.item_type.as_str())
            .execute(&mut **conn)
            .await?;
    }
    Ok(())
}

pub async fn collection_update_items(
    conn: Conn<'_>,
    table: &str,
    pk: &str,
    collection_id: &str,
    existing: &[(String, String)],
    items: &[Item],
) -> ArcResult<()> {
    for i in items {
        if !existing
            .iter()
            .any(|(id, t)| *id == i.item_id && t == i.item_type.as_str())
        {
            return Err(ArcError::no_data(format!(
                "No such item `{}`: `{}` in collection `{}`",
                i.item_type.as_str(),
                i.item_id,
                collection_id
            ))
            .api(-124));
        }
    }
    for i in items {
        let __sql3 = format!("update {table} set amount=? where {pk}=? and item_id=? and type=?");
        sqlx::query(&__sql3)
            .bind(i.amount)
            .bind(collection_id)
            .bind(&i.item_id)
            .bind(i.item_type.as_str())
            .execute(&mut **conn)
            .await?;
    }
    Ok(())
}

/// Level-up helper shared by character module (core/character.py Level.add_exp).
/// Returns Some((new_level, new_exp)) or None when already at max.
pub fn level_add_exp(
    _level: i64,
    exp: f64,
    max_level: i64,
    exp_addition: f64,
) -> Option<(i64, f64)> {
    let steps = crate::constant::level_steps();
    let exp = exp + exp_addition;
    let max_exp = *steps.get(&max_level)? as f64;
    if exp >= max_exp {
        return Some((max_level, max_exp));
    }
    if exp < *steps.get(&1)? as f64 {
        return None; // underflow - treated as error by caller
    }
    // find highest level with step <= exp
    let mut new_level = 1;
    for l in 1..=max_level {
        if let Some(v) = steps.get(&l) {
            if (*v as f64) <= exp {
                new_level = l;
            }
        }
    }
    Some((new_level, exp))
}

/// helper for mission reward items with timestamp (unused now, reserved).
pub fn _unused_now() -> i64 {
    now_millis()
}

/// bind constant_level_steps_get reference used elsewhere.
pub fn _level_steps_ref() -> &'static std::collections::HashMap<i64, i64> {
    crate::constant::level_steps()
}

// keep imports used
#[allow(dead_code)]
fn _use(_: &MySql) {}

/// Referenced by world module for constant alias.
pub mod level_alias {}

pub use crate::constant::level_steps;

/// alias used by database_init module re-exports.
pub mod consts {
    pub const CORE_EXP: i64 = crate::constant::CORE_EXP;
}

/// Exported for course module.
pub const LEVEL_ALIAS: () = ();

/// Wrapper so other modules can reference via crate::constant::level_steps_get.
pub fn constant_level_steps_get(level: i64) -> i64 {
    level_steps().get(&level).copied().unwrap_or(0)
}

/// Exp underflow error shared with character module.
pub fn exp_underflow_error() -> ArcError {
    ArcError::new("EXP value error.")
}
