//! server/present.py routes.

use std::collections::HashMap;

use axum::extract::{Path, Request};
use axum::response::Response;
use serde_json::{json, Value};

use crate::core::present::{claim_user_present, select_user_presents};
use crate::core::user::UserInfo;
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

pub async fn present_info(req: Request) -> Response {
    handle(
        req,
        |data| async move { present_info_inner(&data, None).await },
    )
    .await
}

pub async fn present_info_inner(
    data: &RequestData,
    user_id: Option<i64>,
) -> ArcResult<Option<Value>> {
    let user_id = match user_id {
        Some(u) => u,
        None => auth_user(data).await?,
    };
    crate::db::with_conn(move |tx| {
        Box::pin(async move {
            let list = select_user_presents(tx, user_id).await?;
            Ok(Some(json!(list)))
        })
    })
    .await
}

pub async fn claim_present(Path(params): Path<HashMap<String, String>>, req: Request) -> Response {
    handle_path(Path(params), req, |data| async move {
        let present_id = super::user::path_segment(&data, "present_id")?;
        let _ = UserInfo::new(0);
        with_user(&data, move |tx, user_id| {
            Box::pin(async move {
                claim_user_present(tx, user_id, &present_id).await?;
                Ok(None)
            })
        })
        .await
    })
    .await
}

#[allow(dead_code)]
fn _err(_e: ArcError) {}
