//! server/world.py routes.

use std::collections::HashMap;

use axum::extract::{Path, Request};
use axum::response::Response;
use serde_json::{json, Value};

use crate::core::user::UserInfo;
use crate::core::world::{MapParser, UserMap};
use crate::error::{ArcError, ArcResult};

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

pub async fn world_all(req: Request) -> Response {
    handle(
        req,
        |data| async move { world_all_inner(&data, None).await },
    )
    .await
}

pub async fn world_all_inner(data: &RequestData, user_id: Option<i64>) -> ArcResult<Option<Value>> {
    let user_id = match user_id {
        Some(u) => u,
        None => auth_user(data).await?,
    };
    crate::db::with_conn(move |tx| {
        Box::pin(async move {
            let mut user = UserInfo::new(user_id);
            user.select_user_about_current_map(tx).await?;

            let mut maps = Vec::new();
            for map_id in MapParser::available_map_ids() {
                let mut um = UserMap::new(map_id, user_id);
                um.select(tx).await?;
                maps.push(um.to_dict(true, false, true));
            }
            Ok(Some(json!({
                "current_map": user.current_map.map.map_id,
                "user_id": user_id,
                "maps": maps,
            })))
        })
    })
    .await
}

pub async fn world_in(req: Request) -> Response {
    handle(req, |data| async move {
        let map_id = data.form_req("map_id")?.to_string();
        if !MapParser::is_map_available(&map_id) {
            return Err(ArcError::map_locked("The event map is not available."));
        }
        with_user(&data, move |tx, user_id| {
            Box::pin(async move {
                let mut arcmap = UserMap::new(map_id.clone(), user_id);
                if arcmap.unlock(tx).await? {
                    Ok(Some(arcmap.to_dict(false, false, false)))
                } else {
                    // Python returns None here -> generic unknown error.
                    Err(ArcError::new("Unknown Error").status(500))
                }
            })
        })
        .await
    })
    .await
}

pub async fn world_one(Path(params): Path<HashMap<String, String>>, req: Request) -> Response {
    handle_path(Path(params), req, |data| async move {
        let map_id = super::user::path_segment(&data, "map_id")?;
        if !MapParser::is_map_available(&map_id) {
            return Err(ArcError::map_locked("The event map is not available."));
        }
        with_user(&data, move |tx, user_id| {
            Box::pin(async move {
                let mut arcmap = UserMap::new(map_id.clone(), user_id);
                arcmap.select(tx).await?;
                arcmap.change_user_current_map(tx).await?;
                Ok(Some(json!({
                    "user_id": user_id,
                    "current_map": map_id,
                    "maps": [arcmap.to_dict(true, true, false)],
                })))
            })
        })
        .await
    })
    .await
}
