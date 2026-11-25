//! Web admin API (/api/v1), ported from api/*.py.

pub mod bind;
pub mod bot;
pub mod characters;
pub mod items;
pub mod multiplay;
pub mod presents;
pub mod purchases;
pub mod redeems;
pub mod songs;
pub mod system;
pub mod token;
pub mod users;

use std::future::Future;

use axum::extract::{Path, Request};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Json;
use serde_json::{json, Map as JsonMap, Value};
use sqlx::mysql::MySqlRow;
use sqlx::{Column, MySql, MySqlPool, Row, Transaction};

use crate::config::config;
use crate::core::api_user::{APIUser, Role};
use crate::db::query::Param;
use crate::error::{api_code_msg, api_error_message, ArcError, ArcResult};

use crate::game_api::RequestData;

pub type Conn<'a> = &'a mut Transaction<'static, MySql>;

pub const QUERY_KEYS: &[&str] = &["limit", "offset", "query", "fuzzy_query", "sort"];
pub const PATCH_KEYS: &[&str] = &["create", "update", "remove"];

// ============================ responses ============================

/// success_return(data, status=200, msg='')
pub fn success_return(data: Value, status: u16, msg: &str) -> Response {
    let code = StatusCode::from_u16(status).unwrap_or(StatusCode::OK);
    (code, Json(json!({"code": 0, "data": data, "msg": msg}))).into_response()
}

/// error_return(e, status=200)
pub fn error_return(e: &ArcError, status: u16) -> Response {
    let code = StatusCode::from_u16(status).unwrap_or(StatusCode::OK);
    let data = e.extra_data.clone().unwrap_or_else(|| json!({}));
    let msg = api_error_message(e);
    (
        code,
        Json(json!({"code": e.api_error_code, "data": data, "msg": msg})),
    )
        .into_response()
}

/// Empty data object for success responses.
pub fn empty_data() -> Value {
    Value::Object(JsonMap::new())
}

// ============================ auth ============================

#[derive(Clone)]
pub struct AuthUser {
    pub user_id: i64,
    pub role: Role,
}

impl AuthUser {
    pub fn has_power(&self, power: &str) -> bool {
        self.role.has_power(power)
    }

    /// any(user.role.has_power(y) for y in powers)
    pub fn has_any_power(&self, powers: &[&str]) -> bool {
        powers.iter().any(|p| self.role.has_power(p))
    }
}

pub(crate) async fn resolve_auth(data: &RequestData, powers: &[&str]) -> ArcResult<AuthUser> {
    let token = data
        .header("Token")
        .ok_or_else(|| ArcError::post("No token").api(-1))?;

    let cfg_token = config().api_token.clone();
    if !cfg_token.is_empty() && token == cfg_token {
        let user =
            crate::db::with_conn(|tx| Box::pin(async move { APIUser::system(tx).await })).await?;
        return Ok(AuthUser {
            user_id: user.user_id,
            role: user.role,
        });
    }

    let token = token.to_string();
    let powers: Vec<String> = powers.iter().map(|p| p.to_string()).collect();
    crate::db::with_conn(move |tx| {
        Box::pin(async move {
            let user_id = match APIUser::from_api_token(tx, &token).await {
                Ok(u) => u,
                // api_auth.role_required wraps token lookup failures as 401.
                Err(mut e) => {
                    e.status = 401;
                    return Err(e);
                }
            };
            let role = APIUser::role_of_user(tx, user_id).await?;
            let allowed = if powers.is_empty() {
                true
            } else {
                powers.iter().any(|p| role.has_power(p))
            };
            if !allowed {
                return Err(ArcError::no_access("No permission").api(-1).status(403));
            }
            Ok(AuthUser { user_id, role })
        })
    })
    .await
}

// ============================ json handling ============================

#[derive(Clone)]
pub struct JsonSpec {
    pub required: Vec<&'static str>,
    pub optional: Vec<&'static str>,
    pub must_change: bool,
    pub batch: bool,
    pub raw: bool,
}

impl JsonSpec {
    pub fn none() -> Self {
        Self {
            required: vec![],
            optional: vec![],
            must_change: false,
            batch: false,
            raw: false,
        }
    }
    pub fn required(keys: Vec<&'static str>) -> Self {
        Self {
            required: keys,
            ..Self::none()
        }
    }
    pub fn optional(keys: Vec<&'static str>) -> Self {
        Self {
            optional: keys,
            ..Self::none()
        }
    }
    pub fn required_optional(required: Vec<&'static str>, optional: Vec<&'static str>) -> Self {
        Self {
            required,
            optional,
            ..Self::none()
        }
    }
    pub fn must_change(mut self) -> Self {
        self.must_change = true;
        self
    }
    pub fn batch() -> Self {
        Self {
            batch: true,
            ..Self::none()
        }
    }
    pub fn raw() -> Self {
        Self {
            raw: true,
            ..Self::none()
        }
    }
}

/// request_json_handle equivalent.
pub(crate) fn extract_json(data: &RequestData, spec: &JsonSpec) -> ArcResult<Value> {
    let mut json_data: Value = if data.raw_body_len > 0 {
        data.json.clone().unwrap_or_else(|| json!({}))
    } else if data.method == "GET" && data.query_opt("query").is_some() {
        // axios can't send a body with GET; the admin panel uses ?query=<b64 json>
        let raw = data.query_opt("query").unwrap_or("");
        let decoded = crate::util::b64_decode(raw)
            .map_err(|_| ArcError::post("Invalid URL parameter").api(-105))?;
        serde_json::from_slice(&decoded)
            .map_err(|_| ArcError::post("Invalid URL parameter").api(-105))?
    } else {
        json!({})
    };
    if !json_data.is_object() {
        json_data = json!({});
    }

    if spec.raw {
        return Ok(json_data);
    }

    let mut out = JsonMap::new();
    for key in &spec.required {
        let v = json_data
            .get(*key)
            .cloned()
            .ok_or_else(|| ArcError::input(format!("Missing parameter: {key}")).api(-100))?;
        out.insert((*key).to_string(), v);
    }
    if spec.batch {
        for key in PATCH_KEYS {
            if let Some(v) = json_data.get(*key) {
                if !v.is_array() {
                    return Err(
                        ArcError::input(format!("Parameter {key} must be a list")).api(-100)
                    );
                }
                out.insert((*key).to_string(), v.clone());
            }
        }
        if out.is_empty() {
            return Err(ArcError::input("No change").api(-100));
        }
    } else {
        for key in &spec.optional {
            if let Some(v) = json_data.get(*key) {
                out.insert((*key).to_string(), v.clone());
            }
        }
        if spec.must_change && out.is_empty() {
            return Err(ArcError::input("No change").api(-100));
        }
    }
    Ok(Value::Object(out))
}

// ============================ handler wrappers ============================

pub async fn api_handler<F, Fut>(req: Request, powers: &[&str], spec: JsonSpec, f: F) -> Response
where
    F: FnOnce(AuthUser, Value) -> Fut,
    Fut: Future<Output = ArcResult<Value>>,
{
    let data = RequestData::from_request(req).await;
    run_api(&data, powers, spec, f).await
}

pub async fn api_handler_path<F, Fut>(
    params: Path<std::collections::HashMap<String, String>>,
    req: Request,
    powers: &[&str],
    spec: JsonSpec,
    f: F,
) -> Response
where
    F: FnOnce(AuthUser, Value, std::collections::HashMap<String, String>) -> Fut,
    Fut: Future<Output = ArcResult<Value>>,
{
    let mut data = RequestData::from_request(req).await;
    let path = params.0;
    data.path_params = path.clone();
    run_api_path(&data, path, powers, spec, f).await
}

async fn run_api<F, Fut>(data: &RequestData, powers: &[&str], spec: JsonSpec, f: F) -> Response
where
    F: FnOnce(AuthUser, Value) -> Fut,
    Fut: Future<Output = ArcResult<Value>>,
{
    // 1. payload must be valid json when a body was sent
    if data.raw_body_len > 0
        && data.content_type.starts_with("application/json")
        && data.json.is_none()
    {
        return error_return(&ArcError::post("Payload must be a valid json").api(-1), 400);
    }
    // 2. role check
    let auth = match resolve_auth(data, powers).await {
        Ok(a) => a,
        Err(e) => {
            let status = if e.status == 200 { 401 } else { e.status };
            return error_return(&e, status);
        }
    };
    // 3. json params
    let json_data = match extract_json(data, &spec) {
        Ok(v) => v,
        Err(e) => return error_return(&e, 200),
    };
    // 4. handler (api_try)
    match f(auth, json_data).await {
        Ok(v) => success_return(v, 200, ""),
        Err(e) => error_return(&e, e.status),
    }
}

async fn run_api_path<F, Fut>(
    data: &RequestData,
    path: std::collections::HashMap<String, String>,
    powers: &[&str],
    spec: JsonSpec,
    f: F,
) -> Response
where
    F: FnOnce(AuthUser, Value, std::collections::HashMap<String, String>) -> Fut,
    Fut: Future<Output = ArcResult<Value>>,
{
    if data.raw_body_len > 0
        && data.content_type.starts_with("application/json")
        && data.json.is_none()
    {
        return error_return(&ArcError::post("Payload must be a valid json").api(-1), 400);
    }
    let auth = match resolve_auth(data, powers).await {
        Ok(a) => a,
        Err(e) => {
            let status = if e.status == 200 { 401 } else { e.status };
            return error_return(&e, status);
        }
    };
    let json_data = match extract_json(data, &spec) {
        Ok(v) => v,
        Err(e) => return error_return(&e, 200),
    };
    match f(auth, json_data, path).await {
        Ok(v) => success_return(v, 200, ""),
        Err(e) => error_return(&e, e.status),
    }
}

// ============================ SQL helpers ============================

pub async fn fetch_all_rows(tx: Conn<'_>, sql: &str, params: &[Param]) -> ArcResult<Vec<MySqlRow>> {
    let mut q = sqlx::query(sql);
    for p in params {
        q = match p {
            Param::Str(s) => q.bind(s.clone()),
            Param::Int(i) => q.bind(*i),
        };
    }
    Ok(q.fetch_all(&mut **tx).await?)
}

pub async fn fetch_all_as<O>(tx: Conn<'_>, sql: &str, params: &[Param]) -> ArcResult<Vec<O>>
where
    O: for<'r> sqlx::FromRow<'r, MySqlRow> + Send + Unpin,
{
    let mut q = sqlx::query_as::<_, O>(sql);
    for p in params {
        q = match p {
            Param::Str(s) => q.bind(s.clone()),
            Param::Int(i) => q.bind(*i),
        };
    }
    Ok(q.fetch_all(&mut **tx).await?)
}

pub async fn execute_sql(tx: Conn<'_>, sql: &str, params: &[Param]) -> ArcResult<()> {
    let mut q = sqlx::query(sql);
    for p in params {
        q = match p {
            Param::Str(s) => q.bind(s.clone()),
            Param::Int(i) => q.bind(*i),
        };
    }
    q.execute(&mut **tx).await?;
    Ok(())
}

/// Convert a dynamic row into positional JSON values (mixed types like
/// the Python layer's tuple rows).
pub fn row_to_values(row: &MySqlRow) -> Vec<Value> {
    (0..row.len()).map(|i| column_value(row, i)).collect()
}

pub fn row_to_object(row: &MySqlRow) -> JsonMap<String, Value> {
    let mut out = JsonMap::new();
    for i in 0..row.len() {
        let name = row.column(i).name().to_string();
        out.insert(name, column_value(row, i));
    }
    out
}

fn column_value(row: &MySqlRow, idx: usize) -> Value {
    if let Ok(v) = row.try_get::<Option<i64>, _>(idx) {
        return v.map(Value::from).unwrap_or(Value::Null);
    }
    if let Ok(v) = row.try_get::<Option<f64>, _>(idx) {
        return v.map(Value::from).unwrap_or(Value::Null);
    }
    if let Ok(v) = row.try_get::<Option<String>, _>(idx) {
        return v.map(Value::from).unwrap_or(Value::Null);
    }
    if let Ok(v) = row.try_get::<Option<Vec<u8>>, _>(idx) {
        return v
            .map(|b| Value::String(String::from_utf8_lossy(&b).to_string()))
            .unwrap_or(Value::Null);
    }
    Value::Null
}

// ============================ router ============================

pub fn build_router() -> axum::Router {
    let api = axum::Router::new()
        // ---- token ----
        .route(
            "/token",
            post(token::token_post)
                .get(token::token_get)
                .delete(token::token_delete),
        )
        // ---- users ----
        .route("/users", post(users::users_post).get(users::users_get))
        .route(
            "/users/{user_id}",
            get(users::users_user_get).put(users::users_user_put),
        )
        .route("/users/{user_id}/b30", get(users::users_user_b30_get))
        .route("/users/{user_id}/best", get(users::users_user_best_get))
        .route("/users/{user_id}/r30", get(users::users_user_r30_get))
        .route("/users/{user_id}/role", get(users::users_user_role_get))
        .route("/users/{user_id}/rating", get(users::users_user_rating_get))
        // ---- songs ----
        .route("/songs", post(songs::songs_post).get(songs::songs_get))
        .route(
            "/songs/{song_id}",
            get(songs::songs_song_get)
                .put(songs::songs_song_put)
                .delete(songs::songs_song_delete),
        )
        .route(
            "/songs/{song_id}/{difficulty}/rank",
            get(songs::songs_song_difficulty_rank_get),
        )
        // ---- system ----
        .route("/system/operations", get(system::operations_get))
        .route(
            "/system/operations/{operation_name}",
            post(system::operations_operation_post),
        )
        // ---- items ----
        .route("/items", post(items::items_post).get(items::items_get))
        .route(
            "/items/{item_type}/{item_id}",
            get(items::items_item_get)
                .put(items::items_item_put)
                .delete(items::items_item_delete),
        )
        // ---- purchases ----
        .route(
            "/purchases",
            post(purchases::purchases_post).get(purchases::purchases_get),
        )
        .route(
            "/purchases/{purchase_name}",
            get(purchases::purchases_purchase_get)
                .put(purchases::purchases_purchase_put)
                .delete(purchases::purchases_purchase_delete),
        )
        .route(
            "/purchases/{purchase_name}/items",
            get(purchases::purchases_purchase_items_get)
                .patch(purchases::purchases_purchase_items_patch),
        )
        // ---- presents ----
        .route(
            "/presents",
            post(presents::presents_post).get(presents::presents_get),
        )
        .route(
            "/presents/{present_id}",
            get(presents::presents_present_get)
                .put(presents::presents_present_put)
                .delete(presents::presents_present_delete),
        )
        .route(
            "/presents/{present_id}/items",
            get(presents::presents_present_items_get).patch(presents::presents_present_items_patch),
        )
        // ---- redeems ----
        .route(
            "/redeems",
            post(redeems::redeems_post).get(redeems::redeems_get),
        )
        .route(
            "/redeems/{code}",
            get(redeems::redeems_redeem_get)
                .put(redeems::redeems_redeem_put)
                .delete(redeems::redeems_redeem_delete),
        )
        .route(
            "/redeems/{code}/items",
            get(redeems::redeems_redeem_items_get).patch(redeems::redeems_redeem_items_patch),
        )
        // ---- characters ----
        .route("/characters", get(characters::characters_get))
        .route(
            "/characters/{character_id}",
            get(characters::characters_character_get).put(characters::characters_character_put),
        )
        .route(
            "/characters/{character_id}/cores",
            get(characters::characters_character_cores_get)
                .patch(characters::characters_character_cores_patch),
        )
        // ---- bot ----
        .route(
            "/bot/users/by-code/{user_code}",
            get(bot::bot_users_by_code_get),
        )
        .route(
            "/bot/users/{user_id}/recent",
            get(bot::bot_users_recent_get),
        )
        .route(
            "/bot/users/{user_id}/score-history",
            get(bot::bot_users_score_history_get),
        )
        .route("/bot/bind/request", post(bind::bind_request_post))
        .route("/bot/bind/status", get(bind::bind_status_get))
        .route("/bot/bind/remove", post(bind::bind_remove_post))
        .route(
            "/bot/bind/page/{token}",
            get(bind::bind_page).post(bind::bind_page),
        )
        // ---- multiplay ----
        .route("/multiplay/rooms", get(multiplay::rooms_get));

    axum::Router::new().nest("/api/v1", api)
}

#[allow(dead_code)]
fn _touch(_: MySqlPool, _: &dyn Fn() -> String, _: i32, _: &'static str) {
    let _ = api_code_msg(0);
}
