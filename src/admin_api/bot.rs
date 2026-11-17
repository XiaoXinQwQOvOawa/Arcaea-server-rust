//! api/bot.py

use std::collections::HashMap;

use axum::extract::{Path, Request};
use axum::response::Response;
use serde_json::{json, Value};

use crate::core::download::has_idx;
use crate::error::{ArcError, ArcResult};

use super::{api_handler_path, fetch_all_as, JsonSpec};

pub async fn bot_users_by_code_get(
    Path(params): Path<HashMap<String, String>>,
    req: Request,
) -> Response {
    api_handler_path(
        Path(params),
        req,
        &["select"],
        JsonSpec::none(),
        |_auth, _data, path| async move {
            let code = path
                .get("user_code")
                .map(|s| s.trim().to_string())
                .unwrap_or_default();
            crate::db::with_conn(move |tx| {
                Box::pin(async move {
                    let row: Option<(i64, Option<String>, Option<String>, Option<f64>, Option<i64>)> =
                        sqlx::query_as(
                            "select user_id, name, user_code, rating_ptt, is_hide_rating from user where user_code = ? limit 1",
                        )
                        .bind(&code)
                        .fetch_optional(&mut **tx)
                        .await?;
                    let Some((user_id, name, user_code, rating_ptt, hide)) = row else {
                        return Err(ArcError::no_data(format!(
                            "No user with user_code `{code}`"
                        ))
                        .api(-3));
                    };
                    Ok(json!({
                        "user_id": user_id,
                        "name": name.unwrap_or_default(),
                        "user_code": user_code.unwrap_or_default(),
                        "rating_ptt": rating_ptt.unwrap_or(0.0),
                        "is_hide_rating": hide.unwrap_or(0) == 1,
                    }))
                })
            })
            .await
        },
    )
    .await
}

pub async fn bot_users_recent_get(
    Path(params): Path<HashMap<String, String>>,
    req: Request,
) -> Response {
    api_handler_path(
        Path(params),
        req,
        &["select"],
        JsonSpec::none(),
        |_auth, _data, path| async move {
            let user_id: i64 = path
                .get("user_id")
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
            if user_id <= 0 {
                return Err(ArcError::input("Invalid user_id").api(-110));
            }
            crate::db::with_conn(move |tx| {
                Box::pin(async move {
                    let row: Option<(
                        Option<String>,
                        Option<i64>,
                        Option<i64>,
                        Option<i64>,
                        Option<i64>,
                        Option<i64>,
                        Option<i64>,
                        Option<i64>,
                        Option<i64>,
                        Option<i64>,
                        Option<i64>,
                        Option<f64>,
                    )> = sqlx::query_as(
                        "select song_id, difficulty, score, shiny_perfect_count, perfect_count, near_count, miss_count, health, modifier, time_played, clear_type, rating from user where user_id = ? limit 1",
                    )
                    .bind(user_id)
                    .fetch_optional(&mut **tx)
                    .await?;
                    let Some(row) = row else {
                        return Err(ArcError::no_data(format!(
                            "No recent score of user `{user_id}`"
                        ))
                        .api(-3));
                    };
                    if row.0.clone().unwrap_or_default().is_empty() {
                        return Err(ArcError::no_data(format!(
                            "No recent score of user `{user_id}`"
                        ))
                        .api(-3));
                    }
                    Ok(json!({
                        "user_id": user_id,
                        "song_id": row.0,
                        "difficulty": row.1,
                        "score": row.2,
                        "shiny_perfect_count": row.3,
                        "perfect_count": row.4,
                        "near_count": row.5,
                        "miss_count": row.6,
                        "health": row.7,
                        "modifier": row.8,
                        "time_played": row.9,
                        "clear_type": row.10,
                        "rating": row.11,
                    }))
                })
            })
            .await
        },
    )
    .await
}

pub async fn bot_users_score_history_get(
    Path(params): Path<HashMap<String, String>>,
    req: Request,
) -> Response {
    let data = super::RequestData::from_request(req).await;
    let result = async {
        let _auth = super::resolve_auth(&data, &["select"]).await?;
        let user_id: i64 = params
            .get("user_id")
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        if user_id <= 0 {
            return Err(ArcError::input("Invalid user_id").api(-110));
        }
        let json = data.json.clone().unwrap_or_else(|| json!({}));
        let song_id = data
            .query_opt("song_id")
            .map(str::to_string)
            .or_else(|| json.get("song_id").and_then(|v| v.as_str()).map(str::to_string));
        let difficulty = data
            .query_opt("difficulty")
            .and_then(|v| v.parse::<i64>().ok())
            .or_else(|| json.get("difficulty").and_then(|v| v.as_i64()));
        let mut limit = data
            .query_opt("limit")
            .and_then(|v| v.parse::<i64>().ok())
            .or_else(|| json.get("limit").and_then(|v| v.as_i64()))
            .unwrap_or(1000);
        limit = limit.clamp(1, 2000);
        let (Some(song_id), Some(difficulty)) = (song_id, difficulty) else {
            return Err(ArcError::input(
                "song_id and difficulty are required",
            )
            .api(-100));
        };

        let table = if has_idx(&song_id) {
            "log_user_score"
        } else {
            "log_unindexed_score"
        };
        let sql = format!(
            "select time_played, score, shiny_perfect_count, perfect_count, near_count, miss_count, clear_type, rating from {table} where user_id = ? and song_id = ? and difficulty = ? order by time_played asc limit ?"
        );
        crate::db::with_conn(move |tx| {
            Box::pin(async move {
                let rows = fetch_all_as::<(
                    Option<i64>,
                    Option<i64>,
                    Option<i64>,
                    Option<i64>,
                    Option<i64>,
                    Option<i64>,
                    Option<i64>,
                    Option<f64>,
                )>(tx, &sql, &[
                    crate::db::query::Param::Int(user_id),
                    crate::db::query::Param::Str(song_id.clone()),
                    crate::db::query::Param::Int(difficulty),
                    crate::db::query::Param::Int(limit),
                ])
                .await?;
                let data: Vec<Value> = rows
                    .into_iter()
                    .map(|r| {
                        json!({
                            "time_played": r.0,
                            "score": r.1,
                            "shiny_perfect_count": r.2,
                            "perfect_count": r.3,
                            "near_count": r.4,
                            "miss_count": r.5,
                            "clear_type": r.6,
                            "rating": r.7,
                        })
                    })
                    .collect();
                Ok(json!({
                    "user_id": user_id,
                    "song_id": song_id,
                    "difficulty": difficulty,
                    "data": data,
                }))
            })
        })
        .await
    }
    .await;

    match result {
        Ok(v) => super::success_return(v, 200, ""),
        Err(e) => super::error_return(&e, e.status),
    }
}

#[allow(dead_code)]
fn _v(_: Value, _: ArcResult<()>, _: bool) {
    let _ = has_idx("");
    let _ = fetch_all_as::<()>;
}
