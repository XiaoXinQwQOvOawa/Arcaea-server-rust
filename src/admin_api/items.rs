//! api/items.py

use std::collections::HashMap;

use axum::extract::{Path, Request};
use axum::response::Response;
use serde_json::{json, Value};

use crate::core::item::{Item, ItemType};
use crate::db::query::Query;
use crate::error::{ArcError, ArcResult};

use super::{api_handler, api_handler_path, empty_data, fetch_all_as, JsonSpec, QUERY_KEYS};

const ALLOW_ITEM_TYPE: &[&str] = &["pack", "single", "world_song", "character"];

pub async fn items_get(req: Request) -> Response {
    api_handler(
        req,
        &["select"],
        JsonSpec::optional(QUERY_KEYS.to_vec()),
        |_auth, data| async move {
            let query = Query::new(
                Some(vec!["item_id", "type"]),
                Some(vec!["item_id"]),
                Some(vec!["item_id"]),
            )
            .from_dict(&data)?;
            let (sql, params) = query.select_sql("item", None);
            let rows = crate::db::with_conn(move |tx| {
                Box::pin(async move {
                    fetch_all_as::<(String, String, Option<i64>)>(tx, &sql, &params).await
                })
            })
            .await?;
            if rows.is_empty() {
                return Err(ArcError::no_data("No data").api(-2));
            }
            let list: Vec<Value> = rows
                .into_iter()
                .map(|(item_id, item_type, available)| {
                    json!({
                        "id": item_id,
                        "type": item_type,
                        "is_available": available.unwrap_or(0) == 1,
                    })
                })
                .collect();
            Ok(json!(list))
        },
    )
    .await
}

pub async fn items_post(req: Request) -> Response {
    api_handler(
        req,
        &["change"],
        JsonSpec::required_optional(vec!["item_id", "type"], vec!["is_available"]),
        |_auth, data| async move {
            let item_type = data.get("type").and_then(|v| v.as_str()).unwrap_or("");
            if !ALLOW_ITEM_TYPE.contains(&item_type) {
                return Err(ArcError::input(format!("Invalid item type: `{item_type}`")).api(-120));
            }
            crate::db::with_conn(move |tx| {
                Box::pin(async move {
                    let item = Item::from_dict(&data)?;
                    if item.select_exists(tx).await? {
                        return Err(ArcError::data_exist(format!(
                            "Item `{}`: `{}` already exists",
                            item.item_type.as_str(),
                            item.item_id
                        ))
                        .api(-122));
                    }
                    item.insert(tx, false).await?;
                    Ok(item.to_dict(true, false))
                })
            })
            .await
        },
    )
    .await
}

pub async fn items_item_delete(
    Path(params): Path<HashMap<String, String>>,
    req: Request,
) -> Response {
    api_handler_path(
        Path(params),
        req,
        &["change"],
        JsonSpec::none(),
        |_auth, _data, path| async move {
            let item_type = path.get("item_type").cloned().unwrap_or_default();
            let item_id = path.get("item_id").cloned().unwrap_or_default();
            if !ALLOW_ITEM_TYPE.contains(&item_type.as_str()) {
                return Err(ArcError::input(format!("Invalid item type: `{item_type}`")).api(-120));
            }
            crate::db::with_conn(move |tx| {
                Box::pin(async move {
                    let item = Item {
                        item_type: ItemType::from_str(&item_type)?,
                        item_id: item_id.clone(),
                        amount: 1,
                        is_available: true,
                    };
                    if !item.select_exists(tx).await? {
                        return Err(ArcError::no_data(format!(
                            "No such item `{item_type}`: `{item_id}`"
                        ))
                        .api(-121));
                    }
                    item.delete(tx).await?;
                    Ok(empty_data())
                })
            })
            .await
        },
    )
    .await
}

pub async fn items_item_put(Path(params): Path<HashMap<String, String>>, req: Request) -> Response {
    api_handler_path(
        Path(params),
        req,
        &["change"],
        JsonSpec::optional(vec!["is_available"]).must_change(),
        |_auth, data, path| async move {
            let item_type = path.get("item_type").cloned().unwrap_or_default();
            let item_id = path.get("item_id").cloned().unwrap_or_default();
            if !ALLOW_ITEM_TYPE.contains(&item_type.as_str()) {
                return Err(ArcError::input(format!("Invalid item type: `{item_type}`")).api(-120));
            }
            let available = data
                .get("is_available")
                .and_then(|v| v.as_bool())
                .ok_or_else(|| ArcError::input("`is_available` must be a boolean").api(-101))?;
            crate::db::with_conn(move |tx| {
                Box::pin(async move {
                    let mut item = Item {
                        item_type: ItemType::from_str(&item_type)?,
                        item_id: item_id.clone(),
                        amount: 1,
                        is_available: available,
                    };
                    if !item.select_exists(tx).await? {
                        return Err(ArcError::no_data(format!(
                            "No such item `{item_type}`: `{item_id}`"
                        ))
                        .api(-121));
                    }
                    item.update(tx).await?;
                    item.is_available = available;
                    Ok(item.to_dict(true, false))
                })
            })
            .await
        },
    )
    .await
}

pub async fn items_item_get(Path(params): Path<HashMap<String, String>>, req: Request) -> Response {
    api_handler_path(
        Path(params),
        req,
        &["select"],
        JsonSpec::none(),
        |_auth, _data, path| async move {
            let item_type = path.get("item_type").cloned().unwrap_or_default();
            let item_id = path.get("item_id").cloned().unwrap_or_default();
            crate::db::with_conn(move |tx| {
                Box::pin(async move {
                    let mut item = Item {
                        item_type: ItemType::from_str(&item_type)?,
                        item_id: item_id.clone(),
                        amount: 1,
                        is_available: true,
                    };
                    item.select(tx).await?;
                    Ok(item.to_dict(true, false))
                })
            })
            .await
        },
    )
    .await
}

#[allow(dead_code)]
fn _v(_: Value, _: ArcResult<()>) {}
