//! api/characters.py

use std::collections::HashMap;

use axum::extract::{Path, Request};
use axum::response::Response;
use serde_json::{json, Value};

use crate::constant::SKILL_IDS;
use crate::core::character::CharacterCore;
use crate::core::item::Item;
use crate::db::query::Query;
use crate::error::{ArcError, ArcResult};

use super::{api_handler, api_handler_path, fetch_all_as, AuthUser, JsonSpec, QUERY_KEYS};

type CharacterListRow = (
    i64,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<i64>,
    Option<i64>,
    Option<i64>,
    Option<f64>,
    Option<f64>,
    Option<f64>,
    Option<f64>,
    Option<f64>,
    Option<f64>,
    Option<f64>,
    Option<f64>,
    Option<f64>,
);

fn row_to_character(row: &CharacterListRow) -> CharacterCore {
    let mut c = CharacterCore::new(row.0);
    c.name = row.1.clone().unwrap_or_default();
    c.skill_id = row.2.clone();
    c.skill_id_uncap = row.3.clone();
    c.char_type = row.4.unwrap_or(0);
    c.is_uncapped = row.5.unwrap_or(0) == 1;
    c.max_level = row.6.unwrap_or(20);
    c.frag = [
        row.7.unwrap_or(0.0),
        row.10.unwrap_or(0.0),
        row.13.unwrap_or(0.0),
    ];
    c.prog = [
        row.8.unwrap_or(0.0),
        row.11.unwrap_or(0.0),
        row.14.unwrap_or(0.0),
    ];
    c.overdrive = [
        row.9.unwrap_or(0.0),
        row.12.unwrap_or(0.0),
        row.15.unwrap_or(0.0),
    ];
    c
}

pub async fn characters_get(req: Request) -> Response {
    let a = vec![
        "character_id",
        "name",
        "skill_id",
        "skill_id_uncap",
        "char_type",
        "is_uncapped",
    ];
    let b = vec!["name", "skill_id", "skill_id_uncap"];
    let c = vec![
        "name",
        "frag1",
        "prog1",
        "overdrive1",
        "frag20",
        "prog20",
        "overdrive20",
        "frag30",
        "prog30",
        "overdrive30",
    ];
    api_handler(
        req,
        &["select"],
        JsonSpec::optional(QUERY_KEYS.to_vec()),
        move |_auth, data| async move {
            let query =
                Query::new(Some(a.clone()), Some(b.clone()), Some(c.clone())).from_dict(&data)?;
            let (sql, params) = query.select_sql(
                "characters",
                Some(&[
                    "character_id",
                    "name",
                    "skill_id",
                    "skill_id_uncap",
                    "char_type",
                    "is_uncapped",
                    "max_level",
                    "frag1",
                    "prog1",
                    "overdrive1",
                    "frag20",
                    "prog20",
                    "overdrive20",
                    "frag30",
                    "prog30",
                    "overdrive30",
                ]),
            );
            let rows = crate::db::with_conn(move |tx| {
                Box::pin(async move { fetch_all_as::<CharacterListRow>(tx, &sql, &params).await })
            })
            .await?;
            if rows.is_empty() {
                return Err(ArcError::no_data("No data").api(-2));
            }
            let list: Vec<Value> = rows
                .iter()
                .map(|r| row_to_character(r).to_dict(false))
                .collect();
            Ok(json!(list))
        },
    )
    .await
}

pub async fn characters_character_get(
    Path(params): Path<HashMap<String, String>>,
    req: Request,
) -> Response {
    api_handler_path(
        Path(params),
        req,
        &["select"],
        JsonSpec::none(),
        |_auth, _data, path| async move {
            let character_id: i64 = path
                .get("character_id")
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
            crate::db::with_conn(move |tx| {
                Box::pin(async move {
                    let mut c = CharacterCore::new(character_id);
                    c.select(tx).await?;
                    c.select_character_core(tx).await?;
                    Ok(c.to_dict(true))
                })
            })
            .await
        },
    )
    .await
}

fn validate_skill_id(data: &Value, key: &str) -> ArcResult<()> {
    if let Some(v) = data.get(key) {
        let s = v.as_str().unwrap_or("");
        if !s.is_empty() && !SKILL_IDS.contains(&s) {
            return Err(ArcError::input("Invalid skill_id").api(-131));
        }
    }
    Ok(())
}

pub async fn characters_character_put(
    Path(params): Path<HashMap<String, String>>,
    req: Request,
) -> Response {
    let optional = vec![
        "max_level",
        "skill_id",
        "skill_id_uncap",
        "skill_unlock_level",
        "skill_requires_uncap",
        "char_type",
        "is_uncapped",
        "frag1",
        "prog1",
        "overdrive1",
        "frag20",
        "prog20",
        "overdrive20",
        "frag30",
        "prog30",
        "overdrive30",
    ];
    api_handler_path(
        Path(params),
        req,
        &["change"],
        JsonSpec::optional(optional.clone()).must_change(),
        move |_auth, data, path| async move {
            validate_skill_id(&data, "skill_id")?;
            validate_skill_id(&data, "skill_id_uncap")?;
            let character_id: i64 = path
                .get("character_id")
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
            crate::db::with_conn(move |tx| {
                Box::pin(async move {
                    let mut c = CharacterCore::new(character_id);
                    c.select(tx).await?;
                    if let Some(v) = data.get("max_level") {
                        c.max_level = v
                            .as_i64()
                            .ok_or_else(|| ArcError::input("Invalid input").api(-101))?;
                    }
                    if let Some(v) = data.get("skill_id") {
                        c.skill_id = Some(v.as_str().unwrap_or("").to_string());
                    }
                    if let Some(v) = data.get("skill_id_uncap") {
                        c.skill_id_uncap = Some(v.as_str().unwrap_or("").to_string());
                    }
                    if let Some(v) = data.get("skill_unlock_level") {
                        c.skill_unlock_level = v
                            .as_i64()
                            .ok_or_else(|| ArcError::input("Invalid input").api(-101))?;
                    }
                    if let Some(v) = data.get("skill_requires_uncap") {
                        c.skill_requires_uncap = v.as_i64() == Some(1);
                    }
                    if let Some(v) = data.get("char_type") {
                        c.char_type = v
                            .as_i64()
                            .ok_or_else(|| ArcError::input("Invalid input").api(-101))?;
                    }
                    if let Some(v) = data.get("is_uncapped") {
                        c.is_uncapped = v.as_i64() == Some(1);
                    }
                    for key in [
                        "frag1",
                        "prog1",
                        "overdrive1",
                        "frag20",
                        "prog20",
                        "overdrive20",
                        "frag30",
                        "prog30",
                        "overdrive30",
                    ] {
                        let Some(v) = data.get(key) else { continue };
                        let num = v
                            .as_f64()
                            .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
                            .ok_or_else(|| ArcError::input("Invalid input").api(-101))?;
                        let which = if key.starts_with("frag") {
                            0
                        } else if key.starts_with("prog") {
                            1
                        } else {
                            2
                        };
                        let part = if key.ends_with('1') {
                            0
                        } else if key.ends_with("20") {
                            1
                        } else {
                            2
                        };
                        match which {
                            0 => c.frag[part] = num,
                            1 => c.prog[part] = num,
                            _ => c.overdrive[part] = num,
                        }
                    }
                    c.update(tx).await?;
                    Ok(c.to_dict(false))
                })
            })
            .await
        },
    )
    .await
}

pub async fn characters_character_cores_get(
    Path(params): Path<HashMap<String, String>>,
    req: Request,
) -> Response {
    api_handler_path(
        Path(params),
        req,
        &["select"],
        JsonSpec::none(),
        |_auth, _data, path| async move {
            let character_id: i64 = path
                .get("character_id")
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
            crate::db::with_conn(move |tx| {
                Box::pin(async move {
                    let mut c = CharacterCore::new(character_id);
                    c.select_character_core(tx).await?;
                    Ok(json!(c
                        .uncap_cores
                        .iter()
                        .map(|i| json!({"core_type": i.item_id, "amount": i.amount}))
                        .collect::<Vec<_>>()))
                })
            })
            .await
        },
    )
    .await
}

fn forced_core_item(v: &Value) -> ArcResult<Item> {
    let mut d = v.clone();
    d["item_type"] = json!("core");
    d["type"] = json!("core");
    Item::from_dict(&d)
}

pub async fn characters_character_cores_patch(
    Path(params): Path<HashMap<String, String>>,
    req: Request,
) -> Response {
    api_handler_path(
        Path(params),
        req,
        &["change"],
        JsonSpec::batch(),
        |_auth: AuthUser, data, path| async move {
            let character_id: i64 = path
                .get("character_id")
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
            let removes: Vec<Value> = data
                .get("remove")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            let creates: Vec<Value> = data
                .get("create")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            let updates: Vec<Value> = data
                .get("update")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            for x in &updates {
                let amount = x
                    .get("amount")
                    .ok_or_else(|| ArcError::input("`amount` is required in `update`"))?;
                let ok = amount.as_i64().map(|v| v > 0).unwrap_or(false);
                if !ok {
                    return Err(ArcError::input("`amount` must be a positive integer").api(-101));
                }
            }

            crate::db::with_conn(move |tx| {
                Box::pin(async move {
                    let mut ch = CharacterCore::new(character_id);
                    ch.select_character_core(tx).await?;
                    let mut existing: Vec<(String, String)> = ch
                        .uncap_cores
                        .iter()
                        .map(|i| (i.item_id.clone(), "core".to_string()))
                        .collect();
                    let id_str = character_id.to_string();

                    let remove_items: Vec<Item> = removes
                        .iter()
                        .map(forced_core_item)
                        .collect::<ArcResult<_>>()?;
                    crate::core::item::collection_remove_items(
                        tx,
                        "char_item",
                        "character_id",
                        &id_str,
                        &existing,
                        &remove_items,
                    )
                    .await?;
                    for i in &remove_items {
                        existing.retain(|(id, t)| !(*id == i.item_id && t == "core"));
                    }
                    let create_items: Vec<Item> = creates
                        .iter()
                        .map(forced_core_item)
                        .collect::<ArcResult<_>>()?;
                    crate::core::item::collection_add_items(
                        tx,
                        "char_item",
                        "character_id",
                        &id_str,
                        &existing,
                        &create_items,
                    )
                    .await?;
                    for i in &create_items {
                        existing.push((i.item_id.clone(), "core".to_string()));
                    }
                    let update_items: Vec<Item> = updates
                        .iter()
                        .map(forced_core_item)
                        .collect::<ArcResult<_>>()?;
                    crate::core::item::collection_update_items(
                        tx,
                        "char_item",
                        "character_id",
                        &id_str,
                        &existing,
                        &update_items,
                    )
                    .await?;

                    ch.select_character_core(tx).await?;
                    Ok(json!(ch
                        .uncap_cores
                        .iter()
                        .map(|i| json!({"core_type": i.item_id, "amount": i.amount}))
                        .collect::<Vec<_>>()))
                })
            })
            .await
        },
    )
    .await
}
