//! /admin/refresh/<task> internal endpoint (server/admin.py).

use std::collections::HashMap;

use axum::extract::{Path, Request};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;

use crate::config::config;

pub async fn refresh(Path(params): Path<HashMap<String, String>>, req: Request) -> Response {
    let authorized = {
        let token = config().web_admin_token.clone();
        if token.is_empty() {
            false
        } else {
            req.headers()
                .get("X-Admin-Token")
                .and_then(|v| v.to_str().ok())
                == Some(token.as_str())
        }
    };
    if !authorized {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"success": false, "message": "forbidden"})),
        )
            .into_response();
    }

    let Some(task) = params.get("task").cloned() else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({"success": false, "message": "unknown task"})),
        )
            .into_response();
    };

    let result = match task.as_str() {
        "songhash" => {
            crate::core::operation::run_operation("refresh_song_file_cache", &json!({})).await
        }
        "bundle" => {
            crate::core::bundle::BundleParser::re_init();
            Ok(())
        }
        "worldmap" => crate::core::world::MapParser::parse().await,
        _ => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({"success": false, "message": "unknown task"})),
            )
                .into_response()
        }
    };

    match result {
        Ok(()) => (
            StatusCode::OK,
            Json(json!({"success": true, "message": format!("{task} refreshed")})),
        )
            .into_response(),
        Err(e) => {
            log::error!("Admin refresh `{task}` failed: {e}");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"success": false, "message": e.to_string()})),
            )
                .into_response()
        }
    }
}
