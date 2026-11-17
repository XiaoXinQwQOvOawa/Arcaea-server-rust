//! api/redeems.py

use std::collections::HashMap;

use axum::extract::{Path, Request};
use axum::response::Response;
use serde_json::{json, Value};

use crate::core::item::Item;
use crate::core::redeem::Redeem;
use crate::db::query::Query;
use crate::error::{ArcError, ArcResult};

use super::{
    api_handler, api_handler_path, empty_data, fetch_all_as, AuthUser, JsonSpec, QUERY_KEYS,
};

async fn select_items_existing(
    tx: &mut sqlx::Transaction<'static, sqlx::MySql>,
    code: &str,
) -> ArcResult<Vec<(String, String)>> {
    let rows: Vec<(String, String)> =
        sqlx::query_as("select item_id, type from redeem_item where code=?")
            .bind(code)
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

pub async fn redeems_get(req: Request) -> Response {
    api_handler(
        req,
        &["select"],
        JsonSpec::optional(QUERY_KEYS.to_vec()),
        |_auth, data| async move {
            let query = Query::new(
                Some(vec!["code", "type"]),
                Some(vec!["code"]),
                Some(vec!["code"]),
            )
            .from_dict(&data)?;
            let (sql, params) = query.select_sql("redeem", None);
            crate::db::with_conn(move |tx| {
                Box::pin(async move {
                    let rows = fetch_all_as::<(String, Option<i64>)>(tx, &sql, &params).await?;
                    if rows.is_empty() {
                        return Err(ArcError::no_data("No data").api(-2));
                    }
                    let list: Vec<Value> = rows
                        .into_iter()
                        .map(|row| {
                            let mut r = Redeem::default();
                            r.from_list(&(row.0, row.1));
                            r.to_dict(false)
                        })
                        .collect();
                    Ok(json!(list))
                })
            })
            .await
        },
    )
    .await
}

pub async fn redeems_post(req: Request) -> Response {
    api_handler(
        req,
        &["insert"],
        JsonSpec::required_optional(vec!["code", "type"], vec!["items"]),
        |_auth, data| async move {
            let has_items = data.get("items").is_some();
            crate::db::with_conn(move |tx| {
                Box::pin(async move {
                    let r = Redeem::from_dict(&data)?;
                    if r.select_exists(tx).await? {
                        return Err(ArcError::data_exist(format!(
                            "redeem `{}` already exists",
                            r.code
                        )));
                    }
                    r.insert_all(tx).await?;
                    Ok(r.to_dict(has_items))
                })
            })
            .await
        },
    )
    .await
}

pub async fn redeems_redeem_get(
    Path(params): Path<HashMap<String, String>>,
    req: Request,
) -> Response {
    api_handler_path(
        Path(params),
        req,
        &["select"],
        JsonSpec::none(),
        |_auth, _data, path| async move {
            let code = path.get("code").cloned().unwrap_or_default();
            crate::db::with_conn(move |tx| {
                Box::pin(async move {
                    let mut r = Redeem {
                        code: code.clone(),
                        ..Default::default()
                    };
                    r.select(tx).await?;
                    r.select_items(tx).await?;
                    Ok(r.to_dict(true))
                })
            })
            .await
        },
    )
    .await
}

pub async fn redeems_redeem_delete(
    Path(params): Path<HashMap<String, String>>,
    req: Request,
) -> Response {
    api_handler_path(
        Path(params),
        req,
        &["delete"],
        JsonSpec::none(),
        |_auth, _data, path| async move {
            let code = path.get("code").cloned().unwrap_or_default();
            crate::db::with_conn(move |tx| {
                Box::pin(async move {
                    let mut r = Redeem {
                        code: code.clone(),
                        ..Default::default()
                    };
                    r.select(tx).await?;
                    r.delete_all(tx).await?;
                    Ok(empty_data())
                })
            })
            .await
        },
    )
    .await
}

pub async fn redeems_redeem_put(
    Path(params): Path<HashMap<String, String>>,
    req: Request,
) -> Response {
    api_handler_path(
        Path(params),
        req,
        &["change"],
        JsonSpec::optional(vec!["type"]).must_change(),
        |_auth, data, path| async move {
            let code = path.get("code").cloned().unwrap_or_default();
            crate::db::with_conn(move |tx| {
                Box::pin(async move {
                    let mut r = Redeem {
                        code: code.clone(),
                        ..Default::default()
                    };
                    r.select(tx).await?;
                    if let Some(v) = data.get("type") {
                        r.redeem_type = v
                            .as_i64()
                            .ok_or_else(|| ArcError::input("type must be int"))?;
                    }
                    r.update(tx).await?;
                    Ok(r.to_dict(false))
                })
            })
            .await
        },
    )
    .await
}

pub async fn redeems_redeem_items_get(
    Path(params): Path<HashMap<String, String>>,
    req: Request,
) -> Response {
    api_handler_path(
        Path(params),
        req,
        &["select"],
        JsonSpec::none(),
        |_auth, _data, path| async move {
            let code = path.get("code").cloned().unwrap_or_default();
            crate::db::with_conn(move |tx| {
                Box::pin(async move {
                    let mut r = Redeem {
                        code: code.clone(),
                        ..Default::default()
                    };
                    r.select_items(tx).await?;
                    Ok(json!(r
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

pub async fn redeems_redeem_items_patch(
    Path(params): Path<HashMap<String, String>>,
    req: Request,
) -> Response {
    api_handler_path(
        Path(params),
        req,
        &["change"],
        JsonSpec::batch(),
        |_auth: AuthUser, data, path| async move {
            let code = path.get("code").cloned().unwrap_or_default();
            let removes = batch_items(&data, "remove");
            let creates = batch_items(&data, "create");
            let updates = batch_items(&data, "update");
            validate_updates(&updates)?;
            crate::db::with_conn(move |tx| {
                Box::pin(async move {
                    let mut r = Redeem {
                        code: code.clone(),
                        ..Default::default()
                    };
                    r.select_items(tx).await?;
                    let mut existing = select_items_existing(tx, &code).await?;

                    let remove_items = parse_items(&removes)?;
                    crate::core::item::collection_remove_items(
                        tx,
                        "redeem_item",
                        "code",
                        &code,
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
                        "redeem_item",
                        "code",
                        &code,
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
                        "redeem_item",
                        "code",
                        &code,
                        &existing,
                        &update_items,
                    )
                    .await?;

                    r.select_items(tx).await?;
                    Ok(json!(r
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
