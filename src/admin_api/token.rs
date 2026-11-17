//! api/token.py

use axum::extract::Request;
use axum::response::Response;
use serde_json::{json, Value};

use crate::core::api_user::APIUser;
use crate::error::{ArcError, ArcResult};

use super::{api_handler, empty_data, AuthUser, JsonSpec};

pub async fn token_post(req: Request) -> Response {
    let data = super::RequestData::from_request(req).await;
    let result = async {
        if data.raw_body_len > 0
            && data.content_type.starts_with("application/json")
            && data.json.is_none()
        {
            return Err(ArcError::post("Payload must be a valid json")
                .api(-1)
                .status(400));
        }
        let json_data = super::extract_json(&data, &JsonSpec::required(vec!["auth"]))?;
        let auth_b64 = json_data
            .get("auth")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let decoded = crate::util::b64_decode(&auth_b64)
            .map_err(|_| ArcError::post("Invalid post data").api(-100))?;
        let decoded = String::from_utf8(decoded)
            .map_err(|_| ArcError::post("Invalid post data").api(-100))?;
        let (name, password) = decoded
            .split_once(':')
            .ok_or_else(|| ArcError::post("Invalid post data").api(-100))?;
        let name = name.to_string();
        let password = password.to_string();
        let ip = data.remote_ip.clone();

        let (user_id, token) = crate::db::with_conn(move |tx| {
            Box::pin(async move {
                let (uid, token) = APIUser::login(tx, &name, &password, &ip).await?;
                log::info!("API user `{uid}` log in");
                Ok((uid, token))
            })
        })
        .await?;

        Ok(json!({"token": token, "user_id": user_id}))
    }
    .await;

    match result {
        Ok(v) => super::success_return(v, 200, ""),
        Err(e) => super::error_return(&e, e.status),
    }
}

pub async fn token_get(req: Request) -> Response {
    api_handler(
        req,
        &["select_me", "select"],
        JsonSpec::none(),
        |_auth: AuthUser, _data| async move { Ok(empty_data()) },
    )
    .await
}

pub async fn token_delete(req: Request) -> Response {
    api_handler(
        req,
        &["change_me", "select_me", "select"],
        JsonSpec::none(),
        |auth: AuthUser, _data| async move {
            crate::db::with_conn(move |tx| {
                Box::pin(async move { APIUser::logout(tx, auth.user_id).await })
            })
            .await?;
            Ok(empty_data())
        },
    )
    .await
}

#[allow(dead_code)]
fn _v(_: Value, _: ArcResult<()>) {}
