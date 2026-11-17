//! api/purchases.py

use std::collections::HashMap;

use axum::extract::{Path, Request};
use axum::response::Response;
use serde_json::{json, Value};

use crate::core::purchase::Purchase;
use crate::db::query::Query;
use crate::error::{ArcError, ArcResult};

use super::{
    api_handler, api_handler_path, empty_data, fetch_all_as, AuthUser, JsonSpec, QUERY_KEYS,
};

async fn select_items_existing(
    tx: &mut sqlx::Transaction<'static, sqlx::MySql>,
    purchase_name: &str,
) -> ArcResult<Vec<(String, String)>> {
    let rows: Vec<(String, String)> =
        sqlx::query_as("select item_id, type from purchase_item where purchase_name=?")
            .bind(purchase_name)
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

fn parse_items(list: &[Value]) -> ArcResult<Vec<crate::core::item::Item>> {
    list.iter()
        .map(crate::core::item::Item::from_dict)
        .collect()
}

pub async fn purchases_get(req: Request) -> Response {
    api_handler(
        req,
        &["select"],
        JsonSpec::optional(QUERY_KEYS.to_vec()),
        |_auth, data| async move {
            let query = Query::new(
                Some(vec!["purchase_name", "discount_reason"]),
                Some(vec!["purchase_name"]),
                Some(vec![
                    "purchase_name",
                    "price",
                    "orig_price",
                    "discount_from",
                    "discount_to",
                ]),
            )
            .from_dict(&data)?;
            let (sql, params) = query.select_sql("purchase", None);
            crate::db::with_conn(move |tx| {
                Box::pin(async move {
                    let rows = fetch_all_as::<(
                        String,
                        Option<i64>,
                        Option<i64>,
                        Option<i64>,
                        Option<i64>,
                        Option<String>,
                    )>(tx, &sql, &params)
                    .await?;
                    if rows.is_empty() {
                        return Err(ArcError::no_data("No data").api(-2));
                    }
                    let mut list = Vec::new();
                    for row in rows {
                        let mut p = Purchase::default();
                        p.from_list(&row);
                        list.push(p.to_dict(tx, None, false, false).await?);
                    }
                    Ok(json!(list))
                })
            })
            .await
        },
    )
    .await
}

pub async fn purchases_post(req: Request) -> Response {
    api_handler(
        req,
        &["change"],
        JsonSpec::required_optional(
            vec!["purchase_name", "orig_price"],
            vec![
                "price",
                "discount_from",
                "discount_to",
                "discount_reason",
                "items",
            ],
        ),
        |_auth, data| async move {
            let has_items = data.get("items").is_some();
            crate::db::with_conn(move |tx| {
                Box::pin(async move {
                    let p = Purchase::from_dict(&data)?;
                    if p.select_exists(tx).await? {
                        return Err(ArcError::data_exist(format!(
                            "Purchase `{}` already exists",
                            p.purchase_name
                        )));
                    }
                    p.insert_all(tx).await?;
                    p.to_dict(tx, None, has_items, false).await
                })
            })
            .await
        },
    )
    .await
}

pub async fn purchases_purchase_get(
    Path(params): Path<HashMap<String, String>>,
    req: Request,
) -> Response {
    api_handler_path(
        Path(params),
        req,
        &["select"],
        JsonSpec::none(),
        |_auth, _data, path| async move {
            let name = path.get("purchase_name").cloned().unwrap_or_default();
            crate::db::with_conn(move |tx| {
                Box::pin(async move {
                    let mut p = Purchase {
                        purchase_name: name.clone(),
                        ..Default::default()
                    };
                    p.select(tx).await?;
                    p.to_dict(tx, None, true, false).await
                })
            })
            .await
        },
    )
    .await
}

pub async fn purchases_purchase_delete(
    Path(params): Path<HashMap<String, String>>,
    req: Request,
) -> Response {
    api_handler_path(
        Path(params),
        req,
        &["change"],
        JsonSpec::none(),
        |_auth, _data, path| async move {
            let name = path.get("purchase_name").cloned().unwrap_or_default();
            crate::db::with_conn(move |tx| {
                Box::pin(async move {
                    let mut p = Purchase {
                        purchase_name: name.clone(),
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

pub async fn purchases_purchase_put(
    Path(params): Path<HashMap<String, String>>,
    req: Request,
) -> Response {
    api_handler_path(
        Path(params),
        req,
        &["change"],
        JsonSpec::optional(vec![
            "price",
            "orig_price",
            "discount_from",
            "discount_to",
            "discount_reason",
        ])
        .must_change(),
        |_auth, data, path| async move {
            let name = path.get("purchase_name").cloned().unwrap_or_default();
            crate::db::with_conn(move |tx| {
                Box::pin(async move {
                    let mut p = Purchase {
                        purchase_name: name.clone(),
                        ..Default::default()
                    };
                    let _ = &name;
                    p.select(tx).await?;
                    for key in ["price", "orig_price", "discount_from", "discount_to"] {
                        if let Some(v) = data.get(key) {
                            let n = v
                                .as_i64()
                                .ok_or_else(|| ArcError::input("Value must be int"))?;
                            match key {
                                "price" => p.price = n,
                                "orig_price" => p.orig_price = n,
                                "discount_from" => p.discount_from = n,
                                _ => p.discount_to = n,
                            }
                        }
                    }
                    if let Some(v) = data.get("discount_reason") {
                        p.discount_reason = v.as_str().unwrap_or("").to_string();
                    }
                    p.update(tx).await?;
                    p.to_dict(tx, None, false, false).await
                })
            })
            .await
        },
    )
    .await
}

pub async fn purchases_purchase_items_get(
    Path(params): Path<HashMap<String, String>>,
    req: Request,
) -> Response {
    api_handler_path(
        Path(params),
        req,
        &["select"],
        JsonSpec::none(),
        |_auth, _data, path| async move {
            let name = path.get("purchase_name").cloned().unwrap_or_default();
            crate::db::with_conn(move |tx| {
                Box::pin(async move {
                    let mut p = Purchase {
                        purchase_name: name.clone(),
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

pub async fn purchases_purchase_items_patch(
    Path(params): Path<HashMap<String, String>>,
    req: Request,
) -> Response {
    api_handler_path(
        Path(params),
        req,
        &["change"],
        JsonSpec::batch(),
        |_auth: AuthUser, data, path| async move {
            let name = path.get("purchase_name").cloned().unwrap_or_default();
            let removes = batch_items(&data, "remove");
            let creates = batch_items(&data, "create");
            let updates = batch_items(&data, "update");
            validate_updates(&updates)?;
            crate::db::with_conn(move |tx| {
                Box::pin(async move {
                    let mut p = Purchase {
                        purchase_name: name.clone(),
                        ..Default::default()
                    };
                    p.select_items(tx).await?;
                    let mut existing = select_items_existing(tx, &name).await?;

                    let remove_items = parse_items(&removes)?;
                    crate::core::item::collection_remove_items(
                        tx,
                        "purchase_item",
                        "purchase_name",
                        &name,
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
                        "purchase_item",
                        "purchase_name",
                        &name,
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
                        "purchase_item",
                        "purchase_name",
                        &name,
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
