//! server/others.py routes: game info, notifications, content bundle,
//! song downloads, finale/insight/unlock helpers, and /compose/aggregate.

use std::sync::OnceLock;

use axum::extract::Request;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};

use crate::config::config;
use crate::core::bundle::BundleDownload;
use crate::core::character::CharacterCore;
use crate::core::download::DownloadList;
use crate::core::item::{Item, ItemType};
use crate::core::notification::get_notification;
use crate::core::system::GameInfo;
use crate::core::user::{user_full_unlock, FullUnlockFeature, UserInfo};
use crate::error::{ArcError, ArcResult};
use crate::limiter::ArcLimiter;

use super::{auth_user, error_return, handle, parse_query, RequestData};

fn download_limiter() -> &'static ArcLimiter {
    static L: OnceLock<ArcLimiter> = OnceLock::new();
    L.get_or_init(|| {
        ArcLimiter::new(
            &format!("{}/day", config().download_times_limit),
            "download",
        )
    })
}

fn generic_error() -> ArcError {
    ArcError::new("Unknown Error").status(500)
}

// ============================ simple endpoints ============================

pub async fn game_info(req: Request) -> Response {
    handle(req, |_data| async move { game_info_inner().await }).await
}

pub async fn game_info_inner() -> ArcResult<Option<Value>> {
    Ok(Some(GameInfo::to_dict()))
}

pub async fn notification_me(req: Request) -> Response {
    handle(req, |data| async move {
        let user_id = auth_user(&data).await?;
        crate::db::with_conn(move |tx| {
            Box::pin(async move {
                let list = get_notification(tx, user_id).await?;
                Ok(Some(json!(list)))
            })
        })
        .await
    })
    .await
}

pub async fn game_content_bundle(req: Request) -> Response {
    handle(req, |data| async move {
        let app_version = data.header("AppVersion").map(str::to_string);
        let bundle_version = data.header("ContentBundle").map(str::to_string);
        let device_id = data.header("DeviceId").map(str::to_string);
        let base_url = data.base_url.clone();
        crate::db::with_conn(move |tx| {
            Box::pin(async move {
                let mut x = BundleDownload::new(tx);
                x.set_client_info(app_version, bundle_version, device_id);
                let list = x.get_bundle_list(&base_url).await?;
                Ok(Some(json!({"orderedResults": list})))
            })
        })
        .await
    })
    .await
}

pub async fn download_song(req: Request) -> Response {
    handle(
        req,
        |data| async move { download_song_inner(&data, None).await },
    )
    .await
}

pub async fn download_song_inner(
    data: &RequestData,
    user_id: Option<i64>,
) -> ArcResult<Option<Value>> {
    let user_id = match user_id {
        Some(u) => u,
        None => auth_user(data).await?,
    };
    let song_ids = data.query_all("sid");
    let url_flag = data.query_opt("url").map(|v| v == "true").unwrap_or(true);
    let base_url = data.base_url.clone();

    crate::db::with_conn(move |tx| {
        Box::pin(async move {
            let user = UserInfo::new(user_id);
            if url_flag && !download_limiter().test(&user_id.to_string()) {
                return Err(
                    ArcError::rate_limit("You have reached the download limit.").with_code(903)
                );
            }
            let mut list = DownloadList {
                user_id,
                url_flag,
                ..Default::default()
            };
            let packs = user.packs(tx).await?;
            let singles = user.singles(tx).await?;
            let world_songs = user.world_songs(tx).await?;
            list.add_songs(tx, song_ids, &base_url, &packs, &singles, &world_songs)
                .await?;
            Ok(Some(list.urls))
        })
    })
    .await
}

pub async fn finale_progress(req: Request) -> Response {
    handle(req, |_data| async move { finale_progress_inner().await }).await
}

pub async fn finale_progress_inner() -> ArcResult<Option<Value>> {
    Ok(Some(json!({"percentage": 100000})))
}

pub async fn finale_start(req: Request) -> Response {
    handle(req, |data| async move {
        let user_id = auth_user(&data).await?;
        crate::db::with_conn(move |tx| {
            Box::pin(async move {
                let item = Item {
                    item_type: ItemType::Character,
                    item_id: "55".into(),
                    amount: 1,
                    is_available: true,
                };
                item.user_claim(tx, user_id).await?;
                Ok(Some(json!({})))
            })
        })
        .await
    })
    .await
}

pub async fn finale_end(req: Request) -> Response {
    handle(req, |data| async move {
        let user_id = auth_user(&data).await?;
        crate::db::with_conn(move |tx| {
            Box::pin(async move {
                let item = Item {
                    item_type: ItemType::Character,
                    item_id: "5".into(),
                    amount: 1,
                    is_available: true,
                };
                item.user_claim(tx, user_id).await?;
                Ok(Some(json!({})))
            })
        })
        .await
    })
    .await
}

pub async fn insight_complete(
    axum::extract::Path(params): axum::extract::Path<std::collections::HashMap<String, String>>,
    req: Request,
) -> Response {
    super::handle_path(axum::extract::Path(params), req, |data| async move {
        let pack_id = super::user::path_segment(&data, "pack_id")?;
        let user_id = auth_user(&data).await?;
        crate::db::with_conn(move |tx| {
            Box::pin(async move {
                let mut u = UserInfo::new(user_id);
                if pack_id == "eden_append_1" {
                    let item = Item {
                        item_type: ItemType::Character,
                        item_id: "72".into(),
                        amount: 1,
                        is_available: true,
                    };
                    item.user_claim(tx, user_id).await?;
                    u.update_user_column(tx, "insight_state", json!(1)).await?;
                } else if pack_id == "lephon" {
                    u.update_user_column(tx, "insight_state", json!(3)).await?;
                } else {
                    return Err(ArcError::new("Invalid pack_id").with_code(151).status(404));
                }
                Ok(Some(json!({"insight_state": u.insight_state})))
            })
        })
        .await
    })
    .await
}

pub async fn awaken_maya(req: Request) -> Response {
    handle(req, |data| async move {
        let user_id = auth_user(&data).await?;
        crate::db::with_conn(move |tx| {
            Box::pin(async move {
                let full = user_full_unlock(tx, user_id, FullUnlockFeature::Character).await;
                let mut ch = CharacterCore::new(71);
                ch.select_character_info(tx, user_id, full).await?;
                let _ = ch.character_uncap(tx, user_id, full).await;
                Ok(Some(json!({
                    "user_id": user_id,
                    "updated_characters": [ch.to_game_dict()],
                })))
            })
        })
        .await
    })
    .await
}

async fn claim_and_list_characters(user_id: i64, item_id: &str) -> ArcResult<Option<Value>> {
    let item_id = item_id.to_string();
    crate::db::with_conn(move |tx| {
        Box::pin(async move {
            let item = Item {
                item_type: ItemType::Character,
                item_id: item_id.clone(),
                amount: 1,
                is_available: true,
            };
            item.user_claim(tx, user_id).await?;
            let mut user = UserInfo::new(user_id);
            user.select_user(tx).await?;
            let ids = user.characters_list(tx).await?;
            let full = user_full_unlock(tx, user_id, FullUnlockFeature::Character).await;
            let mut characters = Vec::new();
            for id in ids {
                let mut ch = CharacterCore::new(id);
                if ch.select_character_info(tx, user_id, full).await.is_ok() {
                    characters.push(ch.to_game_dict());
                }
            }
            Ok(Some(json!({"characters": characters})))
        })
    })
    .await
}

pub async fn konzetsu_saya(req: Request) -> Response {
    handle(req, |data| async move {
        let user_id = auth_user(&data).await?;
        claim_and_list_characters(user_id, "97").await
    })
    .await
}

pub async fn konzetsu_insight(req: Request) -> Response {
    handle(req, |data| async move {
        let user_id = auth_user(&data).await?;
        claim_and_list_characters(user_id, "98").await
    })
    .await
}

pub async fn applog_me(req: Request) -> Response {
    handle(req, |_data| async move { Ok(Some(json!({}))) }).await
}

// ============================ aggregate ============================

pub async fn aggregate(req: Request) -> Response {
    let data = RequestData::from_request(req).await;
    match aggregate_inner(&data).await {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => {
            if config().allow_warning_log {
                log::warn!("aggregate error: {e}");
            }
            error_return(&e)
        }
    }
}

async fn aggregate_inner(data: &RequestData) -> ArcResult<Value> {
    let calls = data.query_opt("calls").ok_or_else(generic_error)?;
    let parsed: Value = serde_json::from_str(calls).map_err(|_| generic_error())?;
    let arr = parsed.as_array().cloned().ok_or_else(generic_error)?;
    if arr.len() > 10 {
        return Err(generic_error());
    }

    let mut values: Vec<Value> = Vec::new();
    for item in arr {
        let endpoint = item
            .get("endpoint")
            .and_then(|v| v.as_str())
            .ok_or_else(generic_error)?;
        let id = item.get("id").cloned().unwrap_or(Value::Null);
        let (path, query) = match endpoint.split_once('?') {
            Some((p, q)) => (p, q),
            None => (endpoint, ""),
        };
        let inner = RequestData {
            headers: data.headers.clone(),
            query: parse_query(query),
            form: Vec::new(),
            json: None,
            remote_ip: data.remote_ip.clone(),
            base_url: data.base_url.clone(),
            method: "GET".into(),
            path_params: Default::default(),
            raw_body_len: 0,
            content_type: String::new(),
        };

        match dispatch(path, &inner).await {
            Ok(v) => values.push(json!({
                "id": id,
                "value": v.unwrap_or(Value::Null),
            })),
            Err(e) => {
                let mut resp = json!({
                    "success": false,
                    "error_code": e.error_code,
                    "id": id,
                });
                if let Some(extra) = e.extra_data {
                    resp["extra"] = extra;
                }
                return Ok(resp);
            }
        }
    }
    Ok(json!({"success": true, "value": values}))
}

/// map_dict from server/others.py
async fn dispatch(path: &str, inner: &RequestData) -> ArcResult<Option<Value>> {
    match path {
        "/user/me" => super::user::user_me_inner(inner, None).await,
        "/purchase/bundle/pack" => super::purchase::bundle_pack_inner(inner, None).await,
        "/serve/download/me/song" => download_song_inner(inner, None).await,
        "/game/info" => game_info_inner().await,
        "/present/me" => super::present::present_info_inner(inner, None).await,
        "/world/map/me" => super::world::world_all_inner(inner, None).await,
        "/score/song/friend" => super::score::song_score_friend_inner(inner, None).await,
        "/purchase/bundle/bundle" => Ok(Some(json!([]))),
        "/finale/progress" => finale_progress_inner().await,
        "/purchase/bundle/single" => super::purchase::get_single_inner(inner, None).await,
        _ => Err(generic_error()),
    }
}
