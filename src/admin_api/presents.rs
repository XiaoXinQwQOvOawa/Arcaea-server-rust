//! api/presents.py

use std::collections::HashMap;

use axum::extract::{Path, Request};
use axum::response::Response;
use serde_json::{json, Value};

use crate::core::item::Item;
use crate::core::present::Present;
use crate::db::query::Query;
use crate::error::{ArcError, ArcResult};

use super::{
    api_handler, api_handler_path, empty_data, fetch_all_as, AuthUser, JsonSpec, QUERY_KEYS,
};

async fn select_items_existing(
    tx: &mut sqlx::Transaction<'static, sqlx::MySql>,
    present_id: &str,
) -> ArcResult<Vec<(String, String)>> {
    let rows: Vec<(String, String)> =
        sqlx::query_as("select item_id, type from present_item where present_id=?")
            .bind(present_id)
            .fetch_all(&mut **tx)
            .await?;
    Ok(rows)
}

fn batch_items(data: &Value, key: &str) -> Vec<Value> {
    data.get(key)
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default()
}

fn validate_updates(updates: &[Value]) -> ArcResult<()> {
    for x in updates {
        let amount = x
            .get("amount")
            .ok_or_else(|| ArcError::input("`amount` is required in `update`"))?;
        let ok = amount.as_i64().map(|v| v > 0).unwrap_or(false);
        if !ok {
            return Err(ArcError::input("`amount` must be a positive integer").api(-101));
        }
    }
    Ok(())
}

fn parse_items(list: &[Value]) -> ArcResult<Vec<Item>> {
    list.iter().map(Item::from_dict).collect()
}

pub async fn presents_get(req: Request) -> Response {
    api_handler(
        req,
        &["select"],
        JsonSpec::optional(QUERY_KEYS.to_vec()),
        |_auth, data| async move {
            let query = Query::new(
                Some(vec!["present_id"]),
                Some(vec!["present_id", "description"]),
                Some(vec!["present_id", "expire_ts"]),
            )
            .from_dict(&data)?;
            let (sql, params) = query.select_sql("present", None);
            crate::db::with_conn(move |tx| {
                Box::pin(async move {
                    let rows =
                        fetch_all_as::<(String, Option<i64>, Option<String>)>(tx, &sql, &params)
                            .await?;
                    if rows.is_empty() {
                        return Err(ArcError::no_data("No data").api(-2));
                    }
                    let mut list = Vec::new();
                    for row in rows {
                        let mut p = Present::default();
                        p.from_list(&row);
                        list.push(p.to_dict(false));
                    }
                    Ok(json!(list))
                })
            })
            .await
        },
    )
    .await
}

pub async fn presents_post(req: Request) -> Response {
    api_handler(
        req,
        &["insert"],
        JsonSpec::required_optional(
            vec!["present_id", "description", "expire_ts"],
            vec!["items"],
        ),
        |_auth, data| async move {
            let has_items = data.get("items").is_some();
            crate::db::with_conn(move |tx| {
                Box::pin(async move {
                    let p = Present::from_dict(&data)?;
                    if p.select_exists(tx).await? {
                        return Err(ArcError::data_exist(format!(
                            "Present `{}` already exists",
                            p.present_id
                        )));
                    }
                    p.insert_all(tx).await?;
                    Ok(p.to_dict(has_items))
                })
            })
            .await
        },
    )
    .await
}

pub async fn presents_present_get(
    Path(params): Path<HashMap<String, String>>,
    req: Request,
) -> Response {
    api_handler_path(
        Path(params),
        req,
        &["select"],
        JsonSpec::none(),
        |_auth, _data, path| async move {
            let present_id = path.get("present_id").cloned().unwrap_or_default();
            crate::db::with_conn(move |tx| {
                Box::pin(async move {
                    let mut p = Present {
                        present_id: present_id.clone(),
                        ..Default::default()
                    };
                    p.select(tx).await?;
                    p.select_items(tx).await?;
                    Ok(p.to_dict(true))
                })
            })
            .await
        },
    )
    .await
}

pub async fn presents_present_delete(
    Path(params): Path<HashMap<String, String>>,
    req: Request,
) -> Response {
    api_handler_path(
        Path(params),
        req,
        &["delete"],
        JsonSpec::none(),
        |_auth, _data, path| async move {
            let present_id = path.get("present_id").cloned().unwrap_or_default();
            crate::db::with_conn(move |tx| {
                Box::pin(async move {
                    let mut p = Present {
                        present_id: present_id.clone(),
                        ..Default::default()
                    };
                    p.select(tx).await?;
                    p.delete_all(tx).await?;
                    Ok(empty_data())
                })
            })
            .await
        },
    )
    .await
}

pub async fn presents_present_put(
    Path(params): Path<HashMap<String, String>>,
    req: Request,
) -> Response {
    api_handler_path(
        Path(params),
        req,
        &["change"],
        JsonSpec::optional(vec!["description", "expire_ts"]).must_change(),
        |_auth, data, path| async move {
            let present_id = path.get("present_id").cloned().unwrap_or_default();
            crate::db::with_conn(move |tx| {
                Box::pin(async move {
                    let mut p = Present {
                        present_id: present_id.clone(),
                        ..Default::default()
                    };
                    p.select(tx).await?;
                    if let Some(v) = data.get("description") {
                        p.description = v.as_str().unwrap_or("").to_string();
                    }
                    if let Some(v) = data.get("expire_ts") {
                        p.expire_ts = v
                            .as_i64()
                            .ok_or_else(|| ArcError::input("expire_ts must be int"))?;
                    }
                    p.update(tx).await?;
                    Ok(p.to_dict(false))
                })
            })
            .await
        },
    )
    .await
}

pub async fn presents_present_items_get(
    Path(params): Path<HashMap<String, String>>,
    req: Request,
) -> Response {
    api_handler_path(
        Path(params),
        req,
        &["select"],
        JsonSpec::none(),
        |_auth, _data, path| async move {
            let present_id = path.get("present_id").cloned().unwrap_or_default();
            crate::db::with_conn(move |tx| {
                Box::pin(async move {
                    let mut p = Present {
                        present_id: present_id.clone(),
                        ..Default::default()
                    };
                    p.select_items(tx).await?;
                    Ok(json!(p
                        .items
                        .iter()
                        .map(|i| i.to_dict(true, true))
                        .collect::<Vec<_>>()))
                })
            })
            .await
        },
    )
    .await
}

pub async fn presents_present_items_patch(
    Path(params): Path<HashMap<String, String>>,
    req: Request,
) -> Response {
    api_handler_path(
        Path(params),
        req,
        &["change"],
        JsonSpec::batch(),
        |_auth: AuthUser, data, path| async move {
            let present_id = path.get("present_id").cloned().unwrap_or_default();
            let removes = batch_items(&data, "remove");
            let creates = batch_items(&data, "create");
            let updates = batch_items(&data, "update");
            validate_updates(&updates)?;
            crate::db::with_conn(move |tx| {
                Box::pin(async move {
                    let mut p = Present {
                        present_id: present_id.clone(),
                        ..Default::default()
                    };
                    p.select_items(tx).await?;
                    let mut existing = select_items_existing(tx, &present_id).await?;

                    let remove_items = parse_items(&removes)?;
                    crate::core::item::collection_remove_items(
                        tx,
                        "present_item",
                        "present_id",
                        &present_id,
                        &existing,
                        &remove_items,
                    )
                    .await?;
                    for i in &remove_items {
                        existing.retain(|(id, t)| !(*id == i.item_id && t == i.item_type.as_str()));
                    }
                    let create_items = parse_items(&creates)?;
                    crate::core::item::collection_add_items(
                        tx,
                        "present_item",
                        "present_id",
                        &present_id,
                        &existing,
                        &create_items,
                    )
                    .await?;
                    for i in &create_items {
                        existing.push((i.item_id.clone(), i.item_type.as_str().to_string()));
                    }
                    let update_items = parse_items(&updates)?;
                    crate::core::item::collection_update_items(
                        tx,
                        "present_item",
                        "present_id",
                        &present_id,
                        &existing,
                        &update_items,
                    )
                    .await?;

                    p.select_items(tx).await?;
                    Ok(json!(p
                        .items
                        .iter()
                        .map(|i| i.to_dict(true, true))
                        .collect::<Vec<_>>()))
                })
            })
            .await
        },
    )
    .await
}

#[allow(dead_code)]
fn _v(_: Value, _: ArcResult<()>) {}
