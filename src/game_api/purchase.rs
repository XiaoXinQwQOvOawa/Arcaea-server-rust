//! server/purchase.py routes.

use std::collections::HashMap;

use axum::extract::{Path, Request};
use axum::response::Response;
use serde_json::{json, Value};

use crate::constant::{COURSE_STAMINA_COST, FRAGSTAM_RECOVER_TICK};
use crate::core::item::{Item, ItemType};
use crate::core::purchase::{Purchase, PurchaseList};
use crate::core::redeem::Redeem;
use crate::core::user::UserInfo;
use crate::error::{ArcError, ArcResult};
use crate::util::now_millis;

use super::{auth_user, handle, handle_path, RequestData};

async fn with_user<F>(data: &RequestData, f: F) -> ArcResult<Option<Value>>
where
    F: for<'c> FnOnce(
        &'c mut sqlx::Transaction<'static, sqlx::MySql>,
        i64,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = ArcResult<Option<Value>>> + Send + 'c>,
    >,
{
    let user_id = auth_user(data).await?;
    crate::db::with_conn(|tx| f(tx, user_id)).await
}

pub async fn bundle_pack(req: Request) -> Response {
    handle(
        req,
        |data| async move { bundle_pack_inner(&data, None).await },
    )
    .await
}

pub async fn bundle_pack_inner(
    data: &RequestData,
    user_id: Option<i64>,
) -> ArcResult<Option<Value>> {
    let user_id = match user_id {
        Some(u) => u,
        None => auth_user(data).await?,
    };
    crate::db::with_conn(move |tx| {
        Box::pin(async move {
            let user = UserInfo::new(user_id);
            let purchases = PurchaseList::select_from_type(tx, "pack").await?;
            let mut list = Vec::new();
            for p in &purchases {
                list.push(p.to_dict(tx, Some(&user), true, true).await?);
            }
            Ok(Some(json!(list)))
        })
    })
    .await
}

pub async fn get_single(req: Request) -> Response {
    handle(
        req,
        |data| async move { get_single_inner(&data, None).await },
    )
    .await
}

pub async fn get_single_inner(
    data: &RequestData,
    user_id: Option<i64>,
) -> ArcResult<Option<Value>> {
    let user_id = match user_id {
        Some(u) => u,
        None => auth_user(data).await?,
    };
    crate::db::with_conn(move |tx| {
        Box::pin(async move {
            let user = UserInfo::new(user_id);
            let purchases = PurchaseList::select_from_type(tx, "single").await?;
            let mut list = Vec::new();
            for p in &purchases {
                list.push(p.to_dict(tx, Some(&user), true, true).await?);
            }
            Ok(Some(json!(list)))
        })
    })
    .await
}

pub async fn bundle_bundle(req: Request) -> Response {
    handle(req, |data| async move {
        super::header_check(&data).await?;
        Ok(Some(json!([])))
    })
    .await
}

pub async fn buy_pack_or_single(req: Request) -> Response {
    handle(req, |data| async move {
        let purchase_name = if let Some(v) = data.form_opt("pack_id") {
            Some(v.to_string())
        } else {
            data.form_opt("single_id").map(str::to_string)
        };
        let Some(purchase_name) = purchase_name else {
            return Ok(None);
        };
        with_user(&data, move |tx, user_id| {
            Box::pin(async move {
                let mut user = UserInfo::new(user_id);
                let mut p = Purchase {
                    purchase_name: purchase_name.clone(),
                    ..Default::default()
                };
                p.select(tx).await?;
                p.buy(tx, &mut user).await?;
                let characters = user.characters_list(tx).await?;
                Ok(Some(json!({
                    "user_id": user.user_id,
                    "ticket": user.ticket,
                    "packs": user.packs(tx).await?,
                    "singles": user.singles(tx).await?,
                    "characters": characters,
                })))
            })
        })
        .await
    })
    .await
}

pub async fn buy_special(req: Request) -> Response {
    handle(req, |data| async move {
        let item_id = data
            .form_opt("item_id")
            .ok_or_else(|| ArcError::post("`item_id` is required"))?
            .to_string();
        with_user(&data, move |tx, user_id| {
            Box::pin(async move {
                let mut user = UserInfo::new(user_id);
                let item_type = ItemType::from_str(&item_id)?;
                let p = Purchase {
                    purchase_name: item_id.clone(),
                    price: 50,
                    orig_price: 50,
                    discount_from: -1,
                    discount_to: -1,
                    items: vec![Item {
                        item_type,
                        item_id: item_id.clone(),
                        amount: 1,
                        is_available: true,
                    }],
                    ..Default::default()
                };
                p.buy(tx, &mut user).await?;
                let mut r = json!({
                    "user_id": user.user_id,
                    "ticket": user.ticket,
                });
                if item_id == "stamina6" {
                    user.select_user_about_stamina(tx).await?;
                    r["stamina"] = json!(user.stamina.stamina());
                    r["max_stamina_ts"] = json!(user.stamina.max_stamina_ts);
                    r["world_mode_locked_end_ts"] = json!(-1);
                }
                Ok(Some(r))
            })
        })
        .await
    })
    .await
}

pub async fn purchase_stamina(
    Path(params): Path<HashMap<String, String>>,
    req: Request,
) -> Response {
    handle_path(Path(params), req, |data| async move {
        let buy_stamina_type = super::user::path_segment(&data, "buy_stamina_type")?;
        if buy_stamina_type != "fragment" {
            return Err(ArcError::input("Invalid type of buying stamina"));
        }
        with_user(&data, move |tx, user_id| {
            Box::pin(async move {
                let mut user = UserInfo::new(user_id);
                let next =
                    crate::core::user::select_user_column_int(tx, user_id, "next_fragstam_ts", -1)
                        .await?;
                let now = now_millis();
                if next > now {
                    return Err(ArcError::item_unavailable(
                        "Buying stamina by fragment is not available yet.",
                    )
                    .with_code(905));
                }
                user.next_fragstam_ts = now + FRAGSTAM_RECOVER_TICK;
                user.update_user_column(tx, "next_fragstam_ts", json!(user.next_fragstam_ts))
                    .await?;
                let stamina = Item {
                    item_type: ItemType::Stamina6,
                    item_id: "stamina6".into(),
                    amount: 1,
                    is_available: true,
                };
                stamina.user_claim(tx, user_id).await?;
                user.select_user_about_stamina(tx).await?;
                Ok(Some(json!({
                    "user_id": user.user_id,
                    "stamina": user.stamina.stamina(),
                    "max_stamina_ts": user.stamina.max_stamina_ts,
                    "next_fragstam_ts": user.next_fragstam_ts,
                    "world_mode_locked_end_ts": -1,
                })))
            })
        })
        .await
    })
    .await
}

pub async fn redeem(req: Request) -> Response {
    handle(req, |data| async move {
        let code = data.form_req("code")?.to_string();
        with_user(&data, move |tx, user_id| {
            Box::pin(async move {
                let mut r = Redeem {
                    code: code.clone(),
                    ..Default::default()
                };
                let fragment = r.claim_user_redeem(tx, user_id).await?;
                let coupon = if fragment > 0 {
                    format!("fragment{fragment}")
                } else {
                    String::new()
                };
                Ok(Some(json!({"coupon": coupon})))
            })
        })
        .await
    })
    .await
}

#[allow(dead_code)]
fn _const() -> i64 {
    COURSE_STAMINA_COST
}
