//! server/auth.py routes.

use axum::extract::Request;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;

use crate::core::user::login as user_login;
use crate::error::{ArcError, ArcResult};
use crate::util::b64_decode;

use super::{error_return, header_check, RequestData};

pub async fn login(req: Request) -> Response {
    let data = RequestData::from_request(req).await;
    match login_inner(&data).await {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => error_return(&e),
    }
}

async fn login_inner(data: &RequestData) -> ArcResult<serde_json::Value> {
    header_check(data).await?;

    let auth = data
        .header("Authorization")
        .ok_or_else(|| ArcError::new("Missing Authorization header.").status(400))?;
    if auth.len() < 6 {
        return Err(ArcError::new("Invalid Authorization header.").status(400));
    }
    let decoded = b64_decode(&auth[6..])
        .map_err(|_| ArcError::new("Invalid Authorization header.").status(400))?;
    let decoded = String::from_utf8(decoded)
        .map_err(|_| ArcError::new("Invalid Authorization header.").status(400))?;
    let (name, password) = decoded
        .split_once(':')
        .ok_or_else(|| ArcError::new("Invalid Authorization header.").status(400))?;

    let device_id = data.header("DeviceId").unwrap_or("low_version").to_string();
    let ip = data.remote_ip.clone();
    let name = name.to_string();
    let password = password.to_string();

    let (user_id, token) = crate::db::with_conn(move |tx| {
        Box::pin(async move {
            let (uid, token) = user_login(tx, &name, &password, &device_id, &ip).await?;
            log::info!("User `{uid}` log in");
            Ok((uid, token))
        })
    })
    .await?;

    Ok(json!({
        "success": true,
        "token_type": "Bearer",
        "user_id": user_id,
        "access_token": token,
    }))
}
