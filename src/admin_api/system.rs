//! api/system.py

use std::collections::HashMap;

use axum::extract::{Path, Request};
use axum::response::Response;
use serde_json::{json, Value};

use crate::core::operation::{run_operation, OPERATION_NAMES};
use crate::error::ArcError;

use super::{api_handler, api_handler_path, empty_data, AuthUser, JsonSpec};

pub async fn operations_get(req: Request) -> Response {
    api_handler(
        req,
        &["system"],
        JsonSpec::none(),
        |_auth: AuthUser, _data| async move { Ok(json!(OPERATION_NAMES)) },
    )
    .await
}

pub async fn operations_operation_post(
    Path(params): Path<HashMap<String, String>>,
    req: Request,
) -> Response {
    api_handler_path(
        Path(params),
        req,
        &["system"],
        JsonSpec::raw(),
        |_auth, data, path| async move {
            let operation_name = path.get("operation_name").cloned().unwrap_or_default();
            if !OPERATION_NAMES.contains(&operation_name.as_str()) {
                return Err(
                    ArcError::new(format!("No such operation: `{operation_name}`"))
                        .api(-1)
                        .status(404),
                );
            }
            run_operation(&operation_name, &data).await?;
            Ok(empty_data())
        },
    )
    .await
}

#[allow(dead_code)]
fn _v(_: Value) {}
