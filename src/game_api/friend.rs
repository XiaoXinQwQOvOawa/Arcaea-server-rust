//! server/friend.py routes.

use axum::extract::Request;
use axum::response::Response;
use serde_json::{json, Value};

use crate::core::user::{code_get_id, UserInfo};
use crate::error::ArcResult;

use super::{auth_user, handle, RequestData};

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

pub async fn friend_get(req: Request) -> Response {
    handle(req, |data| async move {
        with_user(&data, |tx, user_id| {
            Box::pin(async move {
                let mut u = UserInfo::new(user_id);
                Ok(Some(json!({"friends": u.friends(tx).await?})))
            })
        })
        .await
    })
    .await
}

pub async fn add_friend(req: Request) -> Response {
    handle(req, |data| async move {
        let friend_code = data.form_req("friend_code")?.to_string();
        with_user(&data, move |tx, user_id| {
            Box::pin(async move {
                let friend_id = code_get_id(tx, &friend_code).await?;
                let u = UserInfo::new(user_id);
                u.add_friend(tx, friend_id).await?;
                let mut u = UserInfo::new(user_id);
                Ok(Some(json!({
                    "user_id": u.user_id,
                    "updatedAt": "2020-09-07T07:32:12.740Z",
                    "createdAt": "2020-09-06T10:05:18.471Z",
                    "friends": u.friends(tx).await?,
                })))
            })
        })
        .await
    })
    .await
}

pub async fn delete_friend(req: Request) -> Response {
    handle(req, |data| async move {
        let friend_id = data.form_i64("friend_id", Some(0)).unwrap_or(0);
        with_user(&data, move |tx, user_id| {
            Box::pin(async move {
                let u = UserInfo::new(user_id);
                u.delete_friend(tx, friend_id).await?;
                let mut u = UserInfo::new(user_id);
                Ok(Some(json!({
                    "user_id": u.user_id,
                    "updatedAt": "2020-09-07T07:32:12.740Z",
                    "createdAt": "2020-09-06T10:05:18.471Z",
                    "friends": u.friends(tx).await?,
                })))
            })
        })
        .await
    })
    .await
}
