//! api/bind.py (QQ bot account binding with email verification)

use std::collections::HashMap;

use axum::extract::{Path, Request};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Response};
use serde_json::{json, Value};

use crate::config::config;
use crate::error::{ArcError, ArcResult};
use crate::util::{b64_encode, now_secs, rand_bytes};

use super::{api_handler, error_return, success_return, AuthUser, JsonSpec, RequestData};

const TOKEN_TTL: i64 = 1800;
const MAX_ATTEMPTS: i64 = 3;

async fn send_mail(to: &str, name: &str, link: &str) -> ArcResult<u16> {
    let cfg = config();
    let key = cfg.resend_api_key.clone();
    let sender = cfg.resend_from.clone();
    if key.is_empty() || sender.is_empty() {
        return Err(ArcError::input("服务端未配置 RESEND_API_KEY / RESEND_FROM").api(-100));
    }
    let html = format!(
        "<p>{name}，你好：</p>\n<p>有人请求把这封邮件对应的 Arcaea 账号绑定到 QQ Bot。请在 30 分钟内打开下面的链接，填入发起绑定的 QQ 号：</p>\n<p><a href=\"{link}\">{link}</a></p>\n<p>如果这不是你本人的操作，请忽略本邮件。</p>"
    );
    let body = json!({
        "from": sender,
        "to": [to],
        "subject": "Arcaea 账号绑定验证",
        "html": html,
    });
    let client = reqwest::Client::new();
    let resp = client
        .post(&cfg.resend_api_url)
        .header("Authorization", format!("Bearer {key}"))
        .header("Content-Type", "application/json")
        .header("User-Agent", "Arcaea-Server/1.0")
        .json(&body)
        .timeout(std::time::Duration::from_secs(15))
        .send()
        .await
        .map_err(|e| ArcError::input(format!("发送邮件失败: {e}")).api(-100))?;
    let status = resp.status().as_u16();
    if !resp.status().is_success() {
        let text = resp.text().await.unwrap_or_default();
        let snippet = text.chars().take(500).collect::<String>();
        return Err(ArcError::input(format!("发送邮件失败: HTTP {status} {snippet}")).api(-100));
    }
    Ok(status)
}

fn digits_only(s: &str) -> String {
    s.chars().filter(|c| c.is_ascii_digit()).collect()
}

fn normalize_user_code(raw: &Value) -> String {
    let s = raw
        .as_str()
        .map(str::to_string)
        .or_else(|| raw.as_i64().map(|v| v.to_string()))
        .unwrap_or_default();
    let digits = digits_only(&s);
    format!("{digits:0>9}")
}

pub async fn bind_request_post(req: Request) -> Response {
    api_handler(
        req,
        &["select"],
        JsonSpec::raw(),
        |_auth: AuthUser, data| async move {
            let user_code = normalize_user_code(&data.get("user_code").cloned().unwrap_or(Value::Null));
            let qq_id = data
                .get("qq_id")
                .map(|v| match v {
                    Value::String(s) => s.trim().to_string(),
                    Value::Number(n) => n.to_string(),
                    _ => String::new(),
                })
                .unwrap_or_default();
            if user_code.trim_matches('0').is_empty() || qq_id.is_empty() {
                return Err(ArcError::input("user_code and qq_id are required").api(-100));
            }

            enum Outcome {
                Json(Value),
                Send { email: String, name: String, link: String },
            }

            let outcome = crate::db::with_conn(move |tx| {
                Box::pin(async move {
                    let row: Option<(i64, Option<String>, Option<String>)> =
                        sqlx::query_as("select user_id, name, email from user where user_code = ?")
                            .bind(&user_code)
                            .fetch_optional(&mut **tx)
                            .await?;
                    let (user_id, name, email) = row.ok_or_else(|| {
                        ArcError::no_data("未找到该好友码对应的账号").api(-3)
                    })?;
                    let name = name.unwrap_or_default();
                    let email = email.unwrap_or_default();

                    let bound: Option<(Option<String>,)> = sqlx::query_as(
                        "select qq_id from bot_bind where user_code = ?",
                    )
                    .bind(&user_code)
                    .fetch_optional(&mut **tx)
                    .await?;
                    if let Some(bound) = bound {
                        if bound.0.as_deref() == Some(qq_id.as_str()) {
                            return Ok(Outcome::Json(json!({
                                "status": "already_bound_same",
                                "name": name,
                            })));
                        }
                        let att: Option<(Option<i64>, Option<i64>)> = sqlx::query_as(
                            "select count, banned from bot_bind_attempt where qq_id = ?",
                        )
                        .bind(&qq_id)
                        .fetch_optional(&mut **tx)
                        .await?;
                        let (prev_count, prev_banned) = match &att {
                            Some((c, b)) => (c.unwrap_or(0), b.unwrap_or(0)),
                            None => (0, 0),
                        };
                        let count = prev_count + 1;
                        let banned = if count > MAX_ATTEMPTS { 1 } else { prev_banned };
                        sqlx::query("REPLACE INTO bot_bind_attempt values(?,?,?,?)")
                            .bind(&qq_id)
                            .bind(count)
                            .bind(banned)
                            .bind(now_secs())
                            .execute(&mut **tx)
                            .await?;
                        if banned == 1 {
                            return Ok(Outcome::Json(json!({
                                "status": "banned",
                                "name": name,
                            })));
                        }
                        return Ok(Outcome::Json(json!({
                            "status": "bound_by_other",
                            "name": name,
                            "attempts": count,
                            "max_attempts": MAX_ATTEMPTS,
                        })));
                    }

                    if email.is_empty() {
                        return Ok(Outcome::Json(json!({"status": "no_email"})));
                    }

                    let now = now_secs();
                    let existing: Option<(String,)> = sqlx::query_as(
                        "select token from bot_bind_request where user_code = ? and qq_id = ? and status = 'pending' and created_at > ? order by created_at desc limit 1",
                    )
                    .bind(&user_code)
                    .bind(&qq_id)
                    .bind(now - TOKEN_TTL)
                    .fetch_optional(&mut **tx)
                    .await?;
                    let token = match existing {
                        Some((t,)) => {
                            sqlx::query("update bot_bind_request set created_at = ? where token = ?")
                                .bind(now)
                                .bind(&t)
                                .execute(&mut **tx)
                                .await?;
                            t
                        }
                        None => {
                            let t = b64_encode(&rand_bytes(32))
                                .replace('+', "-")
                                .replace('/', "_")
                                .replace('=', "");
                            sqlx::query("insert into bot_bind_request values(?,?,?,?,?,?)")
                                .bind(&t)
                                .bind(&user_code)
                                .bind(user_id)
                                .bind(&qq_id)
                                .bind("pending")
                                .bind(now)
                                .execute(&mut **tx)
                                .await?;
                            t
                        }
                    };

                    let base = config().bind_base_url.trim_end_matches('/').to_string();
                    let link = format!("{base}/api/v1/bot/bind/page/{token}");
                    Ok(Outcome::Send {
                        email,
                        name,
                        link,
                    })
                })
            })
            .await?;

            match outcome {
                Outcome::Json(v) => Ok(v),
                Outcome::Send { email, name, link } => {
                    match send_mail(&email, &name, &link).await {
                        Ok(_) => Ok(json!({"status": "email_sent"})),
                        Err(e) => Err(e),
                    }
                }
            }
        },
    )
    .await
}

pub async fn bind_status_get(req: Request) -> Response {
    let data = RequestData::from_request(req).await;
    let result = async {
        let _auth = super::resolve_auth(&data, &["select"]).await?;
        let user_code = normalize_user_code(
            &data
                .query_opt("user_code")
                .map(|s| Value::String(s.to_string()))
                .unwrap_or(Value::Null),
        );
        let qq_id = data.query_opt("qq_id").unwrap_or("").trim().to_string();
        crate::db::with_conn(move |tx| {
            Box::pin(async move {
                let row: Option<(Option<String>, Option<String>)> =
                    sqlx::query_as("select qq_id, name from bot_bind where user_code = ?")
                        .bind(&user_code)
                        .fetch_optional(&mut **tx)
                        .await?;
                if let Some((bound_qq, name)) = row {
                    if bound_qq.as_deref() == Some(qq_id.as_str()) {
                        return Ok(json!({
                            "status": "verified",
                            "name": name.unwrap_or_default(),
                        }));
                    }
                    return Ok(json!({"status": "bound_by_other"}));
                }
                let req_row: Option<(Option<String>,)> = sqlx::query_as(
                    "select status from bot_bind_request where user_code = ? and qq_id = ? order by created_at desc limit 1",
                )
                .bind(&user_code)
                .bind(&qq_id)
                .fetch_optional(&mut **tx)
                .await?;
                Ok(json!({
                    "status": req_row.and_then(|r| r.0).unwrap_or_else(|| "none".into()),
                }))
            })
        })
        .await
    }
    .await;
    match result {
        Ok(v) => success_return(v, 200, ""),
        Err(e) => error_return(&e, e.status),
    }
}

pub async fn bind_remove_post(req: Request) -> Response {
    api_handler(
        req,
        &["select"],
        JsonSpec::raw(),
        |_auth: AuthUser, data| async move {
            let user_code =
                normalize_user_code(&data.get("user_code").cloned().unwrap_or(Value::Null));
            let qq_id = data
                .get("qq_id")
                .map(|v| match v {
                    Value::String(s) => s.trim().to_string(),
                    Value::Number(n) => n.to_string(),
                    _ => String::new(),
                })
                .unwrap_or_default();
            crate::db::with_conn(move |tx| {
                Box::pin(async move {
                    sqlx::query("delete from bot_bind where user_code = ? and qq_id = ?")
                        .bind(&user_code)
                        .bind(&qq_id)
                        .execute(&mut **tx)
                        .await?;
                    sqlx::query("delete from bot_bind_request where user_code = ? and qq_id = ?")
                        .bind(&user_code)
                        .bind(&qq_id)
                        .execute(&mut **tx)
                        .await?;
                    Ok(json!({"status": "removed"}))
                })
            })
            .await
        },
    )
    .await
}

pub async fn bind_page(Path(params): Path<HashMap<String, String>>, req: Request) -> Response {
    let token = params
        .get("token")
        .cloned()
        .unwrap_or_default()
        .trim()
        .to_string();
    let method = req.method().clone();
    let is_post = method == axum::http::Method::POST;

    let result = crate::db::with_conn(move |tx| {
        Box::pin(async move {
            let row: Option<(String, String, Option<String>, Option<i64>)> = sqlx::query_as(
                "select user_code, qq_id, status, created_at from bot_bind_request where token = ?",
            )
            .bind(&token)
            .fetch_optional(&mut **tx)
            .await?;
            log::info!("bind page token={token} found={}", row.is_some());
            let Some((user_code, expected_qq, status, created)) = row else {
                return Ok((StatusCode::NOT_FOUND, "<h3>链接无效</h3>".to_string()));
            };
            let created = created.unwrap_or(0);
            let now = now_secs();
            if now - created > TOKEN_TTL {
                return Ok((
                    StatusCode::GONE,
                    "<h3>链接已过期，请在群里重新发送 /bind</h3>".to_string(),
                ));
            }
            let name_row: Option<(Option<String>,)> =
                sqlx::query_as("select name from user where user_code = ?")
                    .bind(&user_code)
                    .fetch_optional(&mut **tx)
                    .await?;
            let name = name_row
                .and_then(|r| r.0)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| user_code.clone());

            if status.as_deref() == Some("verified") {
                return Ok((
                    StatusCode::OK,
                    format!("<h3>该链接已完成验证，账号：{name}</h3>"),
                ));
            }

            if is_post {
                let bound: Option<(Option<String>,)> =
                    sqlx::query_as("select qq_id from bot_bind where user_code = ?")
                        .bind(&user_code)
                        .fetch_optional(&mut **tx)
                        .await?;
                if let Some((bound_qq,)) = bound {
                    if bound_qq.as_deref() != Some(expected_qq.as_str()) {
                        return Ok((
                            StatusCode::CONFLICT,
                            "<h3>该账号已被其他用户绑定</h3>".to_string(),
                        ));
                    }
                }
                let user_row: Option<(Option<i64>,)> =
                    sqlx::query_as("select user_id from user where user_code = ?")
                        .bind(&user_code)
                        .fetch_optional(&mut **tx)
                        .await?;
                let user_id = user_row.and_then(|r| r.0).unwrap_or(0);
                sqlx::query("REPLACE INTO bot_bind values(?,?,?,?,?)")
                    .bind(&user_code)
                    .bind(user_id)
                    .bind(&expected_qq)
                    .bind(&name)
                    .bind(now)
                    .execute(&mut **tx)
                    .await?;
                sqlx::query("update bot_bind_request set status = ? where token = ?")
                    .bind("verified")
                    .bind(&token)
                    .execute(&mut **tx)
                    .await?;
                sqlx::query("delete from bot_bind_attempt where qq_id = ?")
                    .bind(&expected_qq)
                    .execute(&mut **tx)
                    .await?;
                let time_text = chrono::DateTime::from_timestamp(now, 0)
                    .map(|d| {
                        d.with_timezone(&chrono::Local)
                            .format("%Y-%m-%d %H:%M:%S")
                            .to_string()
                    })
                    .unwrap_or_default();
                return Ok((
                    StatusCode::OK,
                    format!(
                        "<h3>验证成功，账号已绑定：{name}</h3><p>完成时间：{time_text}</p><p>请回到 QQ 群，机器人会发送绑定成功提示。</p>"
                    ),
                ));
            }

            let masked = if expected_qq.len() > 10 {
                format!(
                    "{}...{}",
                    &expected_qq[..6],
                    &expected_qq[expected_qq.len() - 4..]
                )
            } else {
                expected_qq.clone()
            };
            let created_text = chrono::DateTime::from_timestamp(created, 0)
                .map(|d| {
                    d.with_timezone(&chrono::Local)
                        .format("%Y-%m-%d %H:%M:%S")
                        .to_string()
                })
                .unwrap_or_default();
            let expire_text = chrono::DateTime::from_timestamp(created + TOKEN_TTL, 0)
                .map(|d| {
                    d.with_timezone(&chrono::Local)
                        .format("%Y-%m-%d %H:%M:%S")
                        .to_string()
                })
                .unwrap_or_default();
            Ok((
                StatusCode::OK,
                format!(
                    "<!doctype html><meta charset=\"utf-8\">\n<h3>Arcaea 账号绑定确认</h3>\n<p>账号：{name}</p>\n<p>发起时间：{created_text}</p>\n<p>请求来源：QQ {masked}</p>\n<p>链接有效期至：{expire_text}</p>\n<form method=\"post\"><button type=\"submit\">确认绑定</button></form>"
                ),
            ))
        })
    })
    .await;

    match result {
        Ok((status, html)) => (status, Html(html)).into_response(),
        Err(e) => error_return(&e, e.status),
    }
}
