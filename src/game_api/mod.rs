//! Game API layer (server/*.py): request helpers, auth, response mapping,
//! and router assembly for every configured API prefix.

pub mod admin;
pub mod auth;
pub mod course;
pub mod friend;
pub mod mission;
pub mod multiplayer;
pub mod others;
pub mod present;
pub mod purchase;
pub mod score;
pub mod user;
pub mod world;

use std::collections::HashMap;

use axum::body::Bytes;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Map as JsonMap, Value};

use crate::config::config;
use crate::core::bundle::BundleParser;
use crate::core::user::token_get_id;
use crate::error::{ArcError, ArcResult};

// ============================ request data ============================

#[derive(Clone, Default)]
pub struct RequestData {
    pub headers: HeaderMap,
    pub query: Vec<(String, String)>,
    pub form: Vec<(String, String)>,
    pub json: Option<Value>,
    pub remote_ip: String,
    pub base_url: String,
    pub method: String,
    pub path_params: HashMap<String, String>,
    pub raw_body_len: usize,
    pub content_type: String,
}

impl RequestData {
    pub async fn from_request(req: axum::extract::Request) -> Self {
        let headers = req.headers().clone();
        let method = req.method().to_string();
        let query = parse_query(req.uri().query().unwrap_or(""));
        let remote_ip = req
            .extensions()
            .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
            .map(|c| c.0.ip().to_string())
            .unwrap_or_default();

        // base_url: host + scheme (ProxyFix-aware)
        let cfg = config();
        let scheme = if cfg.use_proxy_fix {
            headers
                .get("X-Forwarded-Proto")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("http")
        } else {
            "http"
        };
        let host = if cfg.use_proxy_fix {
            headers
                .get("X-Forwarded-Host")
                .and_then(|v| v.to_str().ok())
                .or_else(|| headers.get(header::HOST).and_then(|v| v.to_str().ok()))
                .unwrap_or("localhost")
        } else {
            headers
                .get(header::HOST)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("localhost")
        };
        let base_url = format!("{scheme}://{host}");

        let content_type = headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();

        let body: Bytes = axum::body::to_bytes(req.into_body(), 64 * 1024 * 1024)
            .await
            .unwrap_or_default();

        let mut form: Vec<(String, String)> = Vec::new();
        let mut json_data: Option<Value> = None;
        if content_type.starts_with("application/json") {
            json_data = serde_json::from_slice(&body).ok();
        } else if content_type.starts_with("application/x-www-form-urlencoded") {
            form = parse_query(std::str::from_utf8(&body).unwrap_or(""));
        } else if content_type.starts_with("multipart/form-data") {
            form = parse_multipart(&content_type, &body);
        }

        Self {
            headers,
            query,
            form,
            json: json_data,
            remote_ip,
            base_url,
            method,
            path_params: HashMap::new(),
            raw_body_len: body.len(),
            content_type,
        }
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|v| v.to_str().ok())
    }

    pub fn form_opt(&self, key: &str) -> Option<&str> {
        self.form
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    pub fn form_req(&self, key: &str) -> ArcResult<&str> {
        self.form_opt(key)
            .ok_or_else(|| ArcError::new(format!("Missing form field `{key}`")).status(400))
    }

    pub fn form_bool(&self, key: &str, default: bool) -> bool {
        match self.form_opt(key) {
            Some(v) => v == "true",
            None => default,
        }
    }

    /// Flask request.form.get(key, default, type=int) equivalent: parses,
    /// falling back to the default on malformed values.
    pub fn form_i64(&self, key: &str, default: Option<i64>) -> Option<i64> {
        self.form_opt(key).and_then(|v| v.parse().ok()).or(default)
    }

    pub fn query_opt(&self, key: &str) -> Option<&str> {
        self.query
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    pub fn query_i64(&self, key: &str, default: Option<i64>) -> Option<i64> {
        self.query_opt(key).and_then(|v| v.parse().ok()).or(default)
    }

    pub fn query_all(&self, key: &str) -> Vec<String> {
        self.query
            .iter()
            .filter(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
            .collect()
    }

    pub fn query_bool(&self, key: &str, default: bool) -> bool {
        match self.query_opt(key) {
            Some(v) => v == "true",
            None => default,
        }
    }
}

pub fn parse_query(qs: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for pair in qs.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = match pair.split_once('=') {
            Some((k, v)) => (k, v),
            None => (pair, ""),
        };
        out.push((url_decode(k), url_decode(v)));
    }
    out
}

pub fn url_decode(s: &str) -> String {
    let bytes = s.replace('+', " ");
    percent_encoding::percent_decode_str(&bytes)
        .decode_utf8_lossy()
        .to_string()
}

fn parse_multipart(content_type: &str, body: &[u8]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let boundary = match content_type.split("boundary=").nth(1) {
        Some(b) => b.trim_matches('"').to_string(),
        None => return out,
    };
    let delim = format!("--{boundary}");
    let body_str = String::from_utf8_lossy(body);
    for part in body_str.split(&delim) {
        let part = part.trim_start_matches("\r\n");
        if part.is_empty() || part.starts_with("--") {
            continue;
        }
        let (head, content) = match part.split_once("\r\n\r\n") {
            Some(x) => x,
            None => continue,
        };
        let name = head
            .lines()
            .find_map(|l| {
                if l.to_ascii_lowercase().starts_with("content-disposition") {
                    l.split("name=\"").nth(1).and_then(|x| x.split('"').next())
                } else {
                    None
                }
            })
            .map(str::to_string);
        if let Some(name) = name {
            let value = content.trim_end_matches("\r\n").to_string();
            out.push((name, value));
        }
    }
    out
}

// ============================ responses ============================

/// success_return(value=None)
pub fn success(value: Option<Value>) -> Response {
    let mut r = JsonMap::new();
    r.insert("success".into(), json!(true));
    if let Some(v) = value {
        r.insert("value".into(), v);
    }
    (StatusCode::OK, Json(Value::Object(r))).into_response()
}

pub fn success_value(value: Value) -> Response {
    success(Some(value))
}

/// error_return(e)
pub fn error_return(e: &ArcError) -> Response {
    let mut r = JsonMap::new();
    r.insert("success".into(), json!(false));
    r.insert("error_code".into(), json!(e.error_code));
    if let Some(extra) = &e.extra_data {
        r.insert("extra".into(), extra.clone());
    }
    let status = StatusCode::from_u16(e.status).unwrap_or(StatusCode::OK);
    (status, Json(Value::Object(r))).into_response()
}

/// Map a handler result to the Flask-like response (arc_try).
pub fn to_response(result: ArcResult<Option<Value>>) -> Response {
    match result {
        Ok(v) => success(v),
        Err(e) => {
            if config().allow_warning_log {
                log::warn!("ArcError: {}|{}: {}", e.error_code, e.api_error_code, e);
            } else {
                log::warn!(" - {}|{}: {}", e.error_code, e.api_error_code, e);
            }
            error_return(&e)
        }
    }
}

// ============================ auth ============================

/// header_check: AppVersion allowlist + ContentBundle version gate.
pub async fn header_check(data: &RequestData) -> ArcResult<()> {
    let cfg = config();
    if !cfg.allow_appversion.is_empty() {
        let app_version = data.header("AppVersion");
        match app_version {
            Some(v) if cfg.allow_appversion.iter().any(|a| a == v) => {}
            _ => return Err(ArcError::low_version("Invalid app version").with_code(5)),
        }
    }
    if data.method == "GET" {
        if let Some(bundle_version) = data.header("ContentBundle") {
            let target = BundleParser::get_target_version(data.header("AppVersion").unwrap_or(""));
            if bundle_version != target {
                return Err(ArcError::low_version("Invalid content bundle version").with_code(11));
            }
        }
    }
    Ok(())
}

/// auth_required equivalent: header_check + bearer token lookup.
pub async fn auth_user(data: &RequestData) -> ArcResult<i64> {
    header_check(data).await?;
    let token = data
        .header("Authorization")
        .ok_or_else(|| ArcError::no_access("No token.").with_code(-4))?;
    if token.len() < 7 {
        return Err(ArcError::no_access("No token.").with_code(-4));
    }
    let token = token[7..].to_string();
    crate::db::with_conn(move |tx| Box::pin(async move { token_get_id(tx, &token).await })).await
}

/// Shared handler wrapper: extract request, run f(data), map the result.
pub async fn handle<F, Fut>(req: axum::extract::Request, f: F) -> Response
where
    F: FnOnce(RequestData) -> Fut,
    Fut: std::future::Future<Output = ArcResult<Option<Value>>>,
{
    let data = RequestData::from_request(req).await;
    to_response(f(data).await)
}

/// Same as `handle`, but with matched path parameters attached.
pub async fn handle_path<F, Fut>(
    params: axum::extract::Path<HashMap<String, String>>,
    req: axum::extract::Request,
    f: F,
) -> Response
where
    F: FnOnce(RequestData) -> Fut,
    Fut: std::future::Future<Output = ArcResult<Option<Value>>>,
{
    let mut data = RequestData::from_request(req).await;
    data.path_params = params.0;
    to_response(f(data).await)
}

// ============================ router ============================

pub fn build_game_router() -> Router {
    Router::new()
        // ---- user ----
        .route("/user", post(user::register))
        .route("/account_nya", post(user::register))
        .route("/user/me", get(user::user_me))
        .route("/user/me/toggle_invasion", post(user::toggle_invasion))
        .route("/user/me/character", post(user::character_change))
        .route(
            "/user/me/character/{character_id}/toggle_uncap",
            post(user::character_toggle_uncap),
        )
        .route(
            "/user/me/character/{character_id}/uncap",
            post(user::character_first_uncap),
        )
        .route(
            "/user/me/character/{character_id}/exp",
            post(user::character_exp),
        )
        .route("/user/me/save", get(user::cloud_get).post(user::cloud_post))
        .route("/user/me/profile", post(user::profile_post))
        .route("/user/me/setting/{set_arg}", post(user::sys_set))
        .route("/user/me/request_delete", post(user::user_delete))
        .route("/account_nya/me/request_delete", post(user::user_delete))
        .route("/user/email/resend_verify", post(user::email_resend_verify))
        .route(
            "/account_nya/email/resend_verify",
            post(user::email_resend_verify),
        )
        .route("/user/verify", post(user::email_verify))
        .route("/account_nya/verify", post(user::email_verify))
        // ---- auth ----
        .route("/auth/login", post(auth::login))
        // ---- friend ----
        .route("/friend/me", get(friend::friend_get))
        .route("/friend/me/add", post(friend::add_friend))
        .route("/friend/me/delete", post(friend::delete_friend))
        // ---- score ----
        .route("/score/token", get(score::score_token))
        .route("/score/token/world", get(score::score_token_world))
        .route("/score/token/course", get(score::score_token_course))
        .route(
            "/score/song",
            get(score::song_score_top).post(score::song_score_post),
        )
        .route("/score/song/me", get(score::song_score_me))
        .route("/score/song/friend", get(score::song_score_friend))
        // ---- world ----
        .route("/world/map/me", get(world::world_all).post(world::world_in))
        .route("/world/map/me/{map_id}", get(world::world_one))
        // ---- purchase ----
        .route("/purchase/bundle/pack", get(purchase::bundle_pack))
        .route("/purchase/bundle/single", get(purchase::get_single))
        .route("/purchase/bundle/bundle", get(purchase::bundle_bundle))
        .route("/purchase/me/pack", post(purchase::buy_pack_or_single))
        .route("/purchase/me/item", post(purchase::buy_special))
        .route(
            "/purchase/me/stamina/{buy_stamina_type}",
            post(purchase::purchase_stamina),
        )
        .route("/purchase/me/redeem", post(purchase::redeem))
        // ---- present ----
        .route("/present/me", get(present::present_info))
        .route(
            "/present/me/claim/{present_id}",
            post(present::claim_present),
        )
        // ---- course ----
        .route("/course/me", get(course::course_me))
        // ---- mission ----
        .route("/mission/me/clear", post(mission::mission_clear))
        .route("/mission/me/claim", post(mission::mission_claim))
        // ---- others ----
        .route("/game/info", get(others::game_info))
        .route("/notification/me", get(others::notification_me))
        .route("/game/content_bundle", get(others::game_content_bundle))
        .route("/serve/download/me/song", get(others::download_song))
        .route("/finale/progress", get(others::finale_progress))
        .route("/finale/finale_start", post(others::finale_start))
        .route("/finale/finale_end", post(others::finale_end))
        .route(
            "/insight/me/complete/{pack_id}",
            post(others::insight_complete),
        )
        .route("/unlock/me/awaken_maya", post(others::awaken_maya))
        .route("/unlock/me/konzetsu_saya", post(others::konzetsu_saya))
        .route(
            "/unlock/me/konzetsu_insight",
            post(others::konzetsu_insight),
        )
        .route("/applog/me/log", post(others::applog_me))
        .route("/compose/aggregate", get(others::aggregate))
        // ---- multiplayer ----
        .route(
            "/multiplayer/me/room/create",
            post(multiplayer::room_create),
        )
        .route(
            "/multiplayer/me/room/join/{room_code}",
            post(multiplayer::room_join),
        )
        .route(
            "/multiplayer/me/update",
            post(multiplayer::multiplayer_update),
        )
        .route(
            "/multiplayer/me/room/{room_code}/invite",
            post(multiplayer::room_invite),
        )
        .route(
            "/multiplayer/me/room/status",
            post(multiplayer::room_status),
        )
        .route(
            "/multiplayer/me/matchmaking/join/",
            post(multiplayer::matchmaking_join),
        )
        .route(
            "/multiplayer/me/matchmaking/status/",
            post(multiplayer::matchmaking_status),
        )
        .route(
            "/multiplayer/me/matchmaking/leave/",
            post(multiplayer::matchmaking_leave),
        )
}

/// Legacy API prefix handler: always {"success": false, "error_code": 5}.
pub async fn old_api_handler(_req: axum::extract::Request) -> Response {
    (
        StatusCode::OK,
        Json(json!({"success": false, "error_code": 5})),
    )
        .into_response()
}

/// Assemble all game routers under every configured prefix.
pub fn build_prefixed_router() -> Router {
    let game = build_game_router();
    let mut router = Router::new();
    for prefix in &config().game_api_prefix {
        let p = prefix.trim_end_matches('/');
        if p.is_empty() {
            router = router.merge(game.clone());
        } else {
            router = router.nest(p, game.clone());
        }
    }
    for prefix in &config().old_game_api_prefix {
        let p = prefix.trim_end_matches('/');
        let old = Router::new().fallback(old_api_handler);
        if p.is_empty() {
            // empty old prefix would swallow everything; skip like Python would
            continue;
        } else {
            router = router.nest(p, old);
        }
    }
    router
}

#[allow(dead_code)]
fn _unused(_m: HashMap<String, Value>) {}
