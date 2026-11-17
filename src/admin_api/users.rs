//! api/users.py

use std::collections::HashMap;

use axum::extract::{Path, Request};
use axum::response::Response;
use serde_json::{json, Map as JsonMap, Value};

use crate::config::config;
use crate::core::api_user::APIUser;
use crate::core::score::{Potential, UserScoreList};
use crate::core::user::{
    set_register_email, set_register_name, set_register_password, update_columns, UserInfo, UserRow,
};
use crate::db::query::Query;
use crate::error::{ArcError, ArcResult};

use super::{
    api_handler, api_handler_path, empty_data, fetch_all_as, fetch_all_rows, row_to_values,
    AuthUser, JsonSpec, QUERY_KEYS,
};

/// set_user_code (core/user.py UserRegister.set_user_code)
async fn set_user_code(
    tx: &mut sqlx::Transaction<'static, sqlx::MySql>,
    code: &str,
) -> ArcResult<String> {
    let valid = code.chars().count() == 9 && code.chars().all(|c| c.is_ascii_digit());
    if !valid {
        return Err(ArcError::input("User code is invalid."));
    }
    let exists: (i64,) = sqlx::query_as("select exists(select * from user where user_code = ?)")
        .bind(code)
        .fetch_one(&mut **tx)
        .await?;
    if exists.0 == 0 {
        Ok(code.to_string())
    } else {
        Err(ArcError::data_exist("User code exists.")
            .with_code(103)
            .api(-212))
    }
}

pub async fn users_post(req: Request) -> Response {
    api_handler(
        req,
        &["change_nya"],
        JsonSpec::required(vec!["name", "password", "email"]),
        |_auth, data| async move {
            let name = data
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let password = data
                .get("password")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let email = data
                .get("email")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            crate::db::with_conn_locked(move |tx| {
                Box::pin(async move {
                    let name = set_register_name(tx, &name).await?;
                    let password = set_register_password(&password)?;
                    let email = set_register_email(tx, &email).await?;
                    let user_id = crate::core::user::register(
                        tx, &name, &password, &email, None, None, false,
                    )
                    .await?;
                    let row: Option<(Option<String>,)> =
                        sqlx::query_as("select user_code from user where user_id = ?")
                            .bind(user_id)
                            .fetch_optional(&mut **tx)
                            .await?;
                    Ok(json!({
                        "user_id": user_id,
                        "user_code": row.and_then(|r| r.0).unwrap_or_default(),
                    }))
                })
            })
            .await
        },
    )
    .await
}

pub async fn users_get(req: Request) -> Response {
    let a = vec!["user_id", "name", "user_code"];
    let b = vec![
        "user_id",
        "name",
        "user_code",
        "join_date",
        "rating_ptt",
        "time_played",
        "ticket",
        "world_rank_score",
    ];
    api_handler(
        req,
        &["select"],
        JsonSpec::optional(QUERY_KEYS.to_vec()),
        move |_auth, data| async move {
            let query =
                Query::new(Some(a.clone()), Some(a.clone()), Some(b.clone())).from_dict(&data)?;
            let (sql, params) = query.select_sql("user", None);
            let rows = crate::db::with_conn(move |tx| {
                Box::pin(async move { fetch_all_as::<UserRow>(tx, &sql, &params).await })
            })
            .await?;
            if rows.is_empty() {
                return Err(ArcError::no_data("No data").api(-2));
            }
            let mut list = Vec::new();
            for row in &rows {
                let mut u = UserInfo::new(row.user_id);
                u.from_row(row);
                list.push(json!({
                    "user_id": u.user_id,
                    "name": u.name,
                    "join_date": u.join_date,
                    "user_code": u.user_code,
                    "rating_ptt": u.rating_ptt(),
                    "character_id": u.character.character_id,
                    "is_char_uncapped": u.character.is_uncapped,
                    "is_char_uncapped_override": u.character.is_uncapped_override,
                    "is_hide_rating": u.is_hide_rating,
                    "ticket": u.ticket,
                }));
            }
            Ok(json!(list))
        },
    )
    .await
}

fn check_user_permission(auth: &AuthUser, user_id: i64) -> ArcResult<()> {
    if user_id <= 0 {
        return Err(ArcError::input("Invalid user_id").api(-110));
    }
    if user_id != auth.user_id && !auth.has_power("select") {
        return Err(ArcError::no_access("No permission").api(-1));
    }
    Ok(())
}

pub async fn users_user_get(Path(params): Path<HashMap<String, String>>, req: Request) -> Response {
    api_handler_path(
        Path(params),
        req,
        &["select", "select_me"],
        JsonSpec::none(),
        |auth, _data, path| async move {
            let user_id: i64 = path
                .get("user_id")
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
            check_user_permission(&auth, user_id)?;
            crate::db::with_conn(move |tx| {
                Box::pin(async move {
                    let mut u = UserInfo::new(user_id);
                    u.to_dict(tx).await
                })
            })
            .await
        },
    )
    .await
}

pub async fn users_user_put(Path(params): Path<HashMap<String, String>>, req: Request) -> Response {
    api_handler_path(
        Path(params),
        req,
        &["change"],
        JsonSpec::optional(vec![
            "name",
            "password",
            "user_code",
            "ticket",
            "email",
            "custom_banner",
        ])
        .must_change(),
        |_auth, data, path| async move {
            let user_id: i64 = path
                .get("user_id")
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
            crate::db::with_conn(move |tx| {
                Box::pin(async move {
                    let mut r = JsonMap::new();
                    r.insert("user_id".into(), json!(user_id));

                    if let Some(v) = data.get("name") {
                        let name = set_register_name(tx, v.as_str().unwrap_or("")).await?;
                        r.insert("name".into(), json!(name));
                    }
                    if let Some(v) = data.get("password") {
                        let pwd = v.as_str().unwrap_or("");
                        if pwd.is_empty() {
                            r.insert("password".into(), json!(""));
                        } else {
                            let pwd = set_register_password(pwd)?;
                            r.insert("password".into(), json!(crate::core::user::hash_pwd(&pwd)));
                        }
                    }
                    if let Some(v) = data.get("email") {
                        let email = set_register_email(tx, v.as_str().unwrap_or("")).await?;
                        r.insert("email".into(), json!(email));
                    }
                    if let Some(v) = data.get("user_code") {
                        let code = set_user_code(tx, v.as_str().unwrap_or("")).await?;
                        r.insert("user_code".into(), json!(code));
                    }
                    if let Some(v) = data.get("ticket") {
                        let t = v
                            .as_i64()
                            .ok_or_else(|| ArcError::input("Ticket must be int"))?;
                        r.insert("ticket".into(), json!(t));
                    }
                    if let Some(v) = data.get("custom_banner") {
                        let banner = v
                            .as_str()
                            .ok_or_else(|| ArcError::input("Value `custom_banner` must be str"))?;
                        r.insert("custom_banner".into(), json!(banner));
                    }

                    let columns: Vec<(&str, Value)> = r
                        .iter()
                        .filter(|(k, _)| k.as_str() != "user_id")
                        .map(|(k, v)| (k.as_str(), v.clone()))
                        .collect();
                    // keys borrow r; build owned pairs instead
                    let owned: Vec<(String, Value)> = r
                        .iter()
                        .filter(|(k, _)| k.as_str() != "user_id")
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect();
                    let _ = columns;
                    update_columns(tx, user_id, &owned).await?;
                    Ok(Value::Object(r))
                })
            })
            .await
        },
    )
    .await
}

pub async fn users_user_b30_get(
    Path(params): Path<HashMap<String, String>>,
    req: Request,
) -> Response {
    api_handler_path(
        Path(params),
        req,
        &["select", "select_me"],
        JsonSpec::none(),
        |auth, _data, path| async move {
            let user_id: i64 = path
                .get("user_id")
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
            check_user_permission(&auth, user_id)?;
            crate::db::with_conn(move |tx| {
                Box::pin(async move {
                    let mut list = UserScoreList::select_from_user(tx, user_id, 30, 0, &[]).await?;
                    if list.is_empty() {
                        return Err(ArcError::no_data(format!(
                            "No best30 data of user `{user_id}`"
                        ))
                        .api(-3));
                    }
                    UserScoreList::select_song_name(tx, &mut list).await?;
                    let rating_sum: f64 = list.iter().map(|s| s.score.rating).sum();
                    let data: Vec<Value> = list.iter().map(|s| s.to_dict(None, false)).collect();
                    Ok(json!({
                        "user_id": user_id,
                        "b30_ptt": rating_sum / 30.0,
                        "data": data,
                    }))
                })
            })
            .await
        },
    )
    .await
}

pub async fn users_user_best_get(
    Path(params): Path<HashMap<String, String>>,
    req: Request,
) -> Response {
    api_handler_path(
        Path(params),
        req,
        &["select", "select_me"],
        JsonSpec::optional(QUERY_KEYS.to_vec()),
        |auth, data, path| async move {
            let user_id: i64 = path
                .get("user_id")
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
            check_user_permission(&auth, user_id)?;
            let query = Query::new(
                Some(vec!["user_id", "song_id", "difficulty"]),
                Some(vec!["song_id"]),
                Some(vec![
                    "rating",
                    "difficulty",
                    "song_id",
                    "score",
                    "time_played",
                ]),
            )
            .from_dict(&data)?;
            let limit = query.limit;
            let offset = query.offset;
            let sort = query.sort.clone();
            crate::db::with_conn(move |tx| {
                Box::pin(async move {
                    let list =
                        UserScoreList::select_from_user(tx, user_id, limit, offset, &sort).await?;
                    if list.is_empty() {
                        return Err(ArcError::no_data(format!(
                            "No best score data of user `{user_id}`"
                        ))
                        .api(-3));
                    }
                    let data: Vec<Value> = list.iter().map(|s| s.to_dict(None, false)).collect();
                    Ok(json!({"user_id": user_id, "data": data}))
                })
            })
            .await
        },
    )
    .await
}

pub async fn users_user_r30_get(
    Path(params): Path<HashMap<String, String>>,
    req: Request,
) -> Response {
    api_handler_path(
        Path(params),
        req,
        &["select", "select_me"],
        JsonSpec::none(),
        |auth, _data, path| async move {
            let user_id: i64 = path
                .get("user_id")
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
            check_user_permission(&auth, user_id)?;
            crate::db::with_conn(move |tx| {
                Box::pin(async move {
                    let mut p = Potential::new(user_id);
                    let recent_10 = p.recent_10(tx).await?;
                    let data = p.recent_30_to_dict_list(tx).await?;
                    Ok(json!({
                        "user_id": user_id,
                        "r10_ptt": recent_10 / 10.0,
                        "data": data,
                    }))
                })
            })
            .await
        },
    )
    .await
}

pub async fn users_user_role_get(
    Path(params): Path<HashMap<String, String>>,
    req: Request,
) -> Response {
    api_handler_path(
        Path(params),
        req,
        &["select", "select_me"],
        JsonSpec::none(),
        |auth, _data, path| async move {
            let user_id: i64 = path
                .get("user_id")
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
            if user_id <= 0 {
                return Err(ArcError::input("Invalid user_id").api(-110));
            }
            if user_id == auth.user_id {
                return Ok(json!({
                    "user_id": auth.user_id,
                    "role": auth.role.role_id,
                    "powers": auth.role.powers.iter().map(|p| p.power_id.clone()).collect::<Vec<_>>(),
                }));
            }
            if !auth.has_power("select") {
                return Err(ArcError::no_access("No permission").api(-1));
            }
            crate::db::with_conn(move |tx| {
                Box::pin(async move {
                    let _ = APIUser::from_api_token;
                    let role = APIUser::role_of_user(tx, user_id).await?;
                    Ok(json!({
                        "user_id": user_id,
                        "role": role.role_id,
                        "powers": role.powers.iter().map(|p| p.power_id.clone()).collect::<Vec<_>>(),
                    }))
                })
            })
            .await
        },
    )
    .await
}

pub async fn users_user_rating_get(
    Path(params): Path<HashMap<String, String>>,
    req: Request,
) -> Response {
    api_handler_path(
        Path(params),
        req,
        &["select", "select_me"],
        JsonSpec::optional(vec!["start_timestamp", "end_timestamp", "duration"]),
        |auth, data, path| async move {
            let user_id: i64 = path
                .get("user_id")
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
            if user_id != auth.user_id && !auth.has_power("select") {
                return Err(ArcError::no_access("No permission").api(-1));
            }
            let start_ts = data.get("start_timestamp").and_then(|v| v.as_i64());
            let end_ts = data.get("end_timestamp").and_then(|v| v.as_i64());
            let duration = data.get("duration").and_then(|v| v.as_i64());
            let mut sql =
                "select time, rating_ptt from log_user_rating where user_id = ?".to_string();
            let mut params = vec![crate::db::query::Param::Int(user_id)];
            if let (Some(s), Some(e)) = (start_ts, end_ts) {
                sql.push_str(" and time between ? and ?");
                params.push(crate::db::query::Param::Int(s));
                params.push(crate::db::query::Param::Int(e));
            } else if let Some(d) = duration {
                let t = crate::util::get_today_timestamp();
                sql.push_str(" and time between ? and ?");
                params.push(crate::db::query::Param::Int(t - d * 24 * 3600));
                params.push(crate::db::query::Param::Int(t));
            }
            let rows = crate::db::with_conn(move |tx| {
                Box::pin(async move { fetch_all_rows(tx, &sql, &params).await })
            })
            .await?;
            let data: Vec<Value> = rows
                .iter()
                .map(|row| {
                    let values = row_to_values(row);
                    json!({
                        "time": values.first().cloned().unwrap_or(Value::Null),
                        "rating_ptt": values.get(1).cloned().unwrap_or(Value::Null),
                    })
                })
                .collect();
            Ok(json!({"user_id": user_id, "data": data}))
        },
    )
    .await
}

#[allow(dead_code)]
fn _touch() {
    let _ = config().max_friend_count;
    let _ = empty_data;
}
