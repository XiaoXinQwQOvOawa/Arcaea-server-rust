//! Root HTTP routes: /, favicon, song/bundle downloads, admin refresh,
//! plus all game API prefixes (main.py).

use std::collections::HashMap;
use std::sync::OnceLock;

use axum::body::Body;
use axum::extract::{Path, Request};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Router;

use crate::config::config;
use crate::core::bundle::BundleDownload;
use crate::core::download::{join_url_path, nginx_secure_link_url, UserDownload};
use crate::error::{ArcError, ArcResult};
use crate::limiter::ArcLimiter;
use crate::util::now_secs;

use crate::game_api::error_return;

fn download_limiter() -> &'static ArcLimiter {
    static L: OnceLock<ArcLimiter> = OnceLock::new();
    L.get_or_init(|| {
        ArcLimiter::new(
            &format!("{}/day", config().download_times_limit),
            "download",
        )
    })
}

pub fn build_router() -> Router {
    let mut router = Router::new()
        .route("/", get(hello))
        .route("/favicon.ico", get(favicon))
        .route("/download/{*file_path}", get(download))
        .route("/bundle_download/{token}", get(bundle_download))
        .route(
            "/admin/refresh/{task}",
            post(crate::game_api::admin::refresh),
        )
        .merge(crate::game_api::build_prefixed_router())
        .merge(crate::admin_api::build_router());
    if config().use_cors {
        router = router.layer(tower_http::cors::CorsLayer::permissive());
    }
    router
}

async fn hello() -> &'static str {
    "Hello World!"
}

async fn favicon() -> Response {
    match tokio::fs::read("static/favicon.ico").await {
        Ok(data) => (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "image/x-icon")],
            data,
        )
            .into_response(),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

fn query_value(req: &Request, key: &str) -> Option<String> {
    let q = req.uri().query()?;
    for pair in q.split('&') {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        if k == key {
            return Some(crate::game_api::url_decode(v));
        }
    }
    None
}

fn ip_of(req: &Request) -> String {
    req.extensions()
        .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
        .map(|c| c.0.ip().to_string())
        .unwrap_or_default()
}

pub async fn download(Path(params): Path<HashMap<String, String>>, req: Request) -> Response {
    let Some(file_path) = params.get("file_path").cloned() else {
        return error_return(&ArcError::new("Unknown Error").status(500));
    };
    let Some((song_id, file_name)) = file_path.split_once('/') else {
        return error_return(&ArcError::new("Unknown Error").status(500));
    };
    let token = query_value(&req, "t");

    let result = async {
        let mut download = UserDownload {
            song_id: song_id.to_string(),
            file_name: file_name.to_string(),
            token,
            ..Default::default()
        };
        crate::db::with_conn(move |tx| {
            Box::pin(async move {
                download.select_for_check(tx).await?;
                let user_key = download.user_id.to_string();
                if !download_limiter().test(&user_key) {
                    return Err(ArcError::rate_limit(format!(
                        "User `{}` has reached the download limit.",
                        download.user_id
                    ))
                    .with_code(903));
                }
                if !download.is_valid() {
                    return Err(ArcError::no_access("Expired token."));
                }
                download_limiter().hit(&user_key);
                Ok(download)
            })
        })
        .await
    }
    .await;

    match result {
        Ok(_d) => match serve_download(&file_path, false).await {
            Ok(resp) => resp,
            Err(e) => error_return(&e),
        },
        Err(e) => {
            if config().allow_warning_log {
                log::warn!("download error: {e}");
            }
            error_return(&e)
        }
    }
}

pub async fn bundle_download(
    Path(params): Path<HashMap<String, String>>,
    req: Request,
) -> Response {
    let Some(token) = params.get("token").cloned() else {
        return error_return(&ArcError::new("Unknown Error").status(500));
    };
    let ip = ip_of(&req);

    let result = crate::db::with_conn(move |tx| {
        Box::pin(async move {
            let mut x = BundleDownload::new(tx);
            x.get_path_by_token(&token, &ip).await
        })
    })
    .await;

    match result {
        Ok(file_path) => match serve_download(&file_path, true).await {
            Ok(resp) => resp,
            Err(e) => error_return(&e),
        },
        Err(e) => {
            if config().allow_warning_log {
                log::warn!("bundle download error: {e}");
            }
            error_return(&e)
        }
    }
}

/// DownloadManager.get_response (localhost / nginx x-accel / nginx secure link).
pub async fn serve_download(file_path: &str, is_bundle: bool) -> ArcResult<Response> {
    let cfg = config();
    match cfg.remote_download_mode.as_str() {
        "nginx" => {
            let url = nginx_secure_link_url(file_path, is_bundle)?;
            Ok((StatusCode::FOUND, [(header::LOCATION, url)]).into_response())
        }
        "s3" => Err(crate::core::download::unsupported_remote_mode("s3")),
        _ => {
            if cfg.download_use_nginx_x_accel_redirect {
                let prefix = if is_bundle {
                    &cfg.bundle_nginx_x_accel_redirect_prefix
                } else {
                    &cfg.nginx_x_accel_redirect_prefix
                };
                let target = join_url_path(prefix, file_path);
                Ok((
                    StatusCode::OK,
                    [
                        (header::CONTENT_TYPE, "application/octet-stream".to_string()),
                        (header::HeaderName::from_static("x-accel-redirect"), target),
                    ],
                )
                    .into_response())
            } else {
                let folder = if is_bundle {
                    &cfg.content_bundle_folder_path
                } else {
                    &cfg.song_file_folder_path
                };
                let path = std::path::Path::new(folder).join(file_path);
                let data = tokio::fs::read(&path).await.map_err(|e| {
                    ArcError::new(format!("File not found: {} ({e})", path.display())).status(404)
                })?;
                let filename = path.file_name().and_then(|f| f.to_str()).unwrap_or("file");
                let content_type = content_type_of(filename);
                Ok((
                    StatusCode::OK,
                    [
                        (header::CONTENT_TYPE, content_type.to_string()),
                        (
                            header::CONTENT_DISPOSITION,
                            format!("attachment; filename=\"{filename}\""),
                        ),
                    ],
                    Body::from(data),
                )
                    .into_response())
            }
        }
    }
}

fn content_type_of(name: &str) -> &'static str {
    match name.rsplit('.').next().unwrap_or("") {
        "ogg" => "audio/ogg",
        "mp4" => "video/mp4",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        _ => "application/octet-stream",
    }
}

#[allow(dead_code)]
fn _touch() -> i64 {
    now_secs()
}
