//! api/multiplay.py

use axum::extract::Request;
use axum::response::Response;
use serde_json::Value;

use crate::core::linkplay::RemoteMultiPlayer;
use crate::error::ArcResult;

use super::{api_handler, AuthUser, JsonSpec};

pub async fn rooms_get(req: Request) -> Response {
    api_handler(
        req,
        &["select"],
        JsonSpec::optional(vec!["offset", "limit"]),
        |_auth: AuthUser, data| async move {
            let offset = data.get("offset").and_then(|v| v.as_i64()).unwrap_or(0);
            let limit = data.get("limit").and_then(|v| v.as_i64()).unwrap_or(100);
            let mut remote = RemoteMultiPlayer::default();
            let rooms = remote.get_rooms(offset, limit).await?;
            Ok(rooms)
        },
    )
    .await
}

#[allow(dead_code)]
fn _v(_: Value, _: ArcResult<()>) {}
