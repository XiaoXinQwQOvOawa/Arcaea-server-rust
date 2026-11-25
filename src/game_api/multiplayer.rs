//! server/multiplayer.py routes.

use serde_json::{json, Value};

use axum::extract::Request;
use axum::response::Response;

use crate::config::config;
use crate::core::linkplay::{MatchStore, Player, RemoteMultiPlayer};
use crate::core::notification::room_invite_from_sender;
use crate::core::user::UserInfo;
use crate::error::ArcError;

use super::{auth_user, handle, RequestData};

const NEW_EYE_ROOM_CODE: &str = "NEWEYE";

fn linkplay_unavailable() -> ArcError {
    ArcError::new("The link play server is unavailable.")
        .with_code(151)
        .status(404)
}

fn endpoint_of(data: &RequestData) -> String {
    let display = &config().linkplay_display_host;
    if !display.is_empty() {
        return display.clone();
    }
    data.header("Host")
        .unwrap_or("localhost")
        .split(':')
        .next()
        .unwrap_or("localhost")
        .to_string()
}

fn client_song_map(data: &RequestData) -> Value {
    data.json
        .as_ref()
        .and_then(|v| v.get("clientSongMap"))
        .cloned()
        .unwrap_or(Value::Null)
}

/// Copy of a room response without the session key / 1KB song bitmap,
/// suitable for debug logging.
fn sanitized_response(r: &Value) -> Value {
    let mut v = r.clone();
    if let Some(obj) = v.as_object_mut() {
        obj.remove("key");
        obj.remove("orderedAllowedSongs");
    }
    v
}

pub async fn room_create(req: Request) -> Response {
    handle(req, |data| async move {
        if config().linkplay_host.is_empty() {
            return Err(linkplay_unavailable());
        }
        let user_id = auth_user(&data).await?;
        let song_map = client_song_map(&data);
        let song_map_entries = song_map.as_object().map(|m| m.len()).unwrap_or(0);
        let end_point = endpoint_of(&data);
        log::info!(
            "Multiplayer room create requested by user {user_id} (clientSongMap entries {song_map_entries})"
        );
        crate::db::with_conn(move |tx| {
            Box::pin(async move {
                let mut player = Player::from_user(tx, user_id).await?;
                player.set_client_song_map(&song_map);
                let mut remote = RemoteMultiPlayer::default();
                remote.create_room(&player).await?;
                let mut r = remote.to_dict();
                r["endPoint"] = json!(end_point);
                r["port"] = json!(config().linkplay_udp_port);
                log::debug!(
                    "Multiplayer room create response: {}",
                    sanitized_response(&r)
                );
                Ok(Some(r))
            })
        })
        .await
    })
    .await
}

pub async fn room_join(
    axum::extract::Path(params): axum::extract::Path<std::collections::HashMap<String, String>>,
    req: Request,
) -> Response {
    super::handle_path(axum::extract::Path(params), req, |data| async move {
        let room_code = super::user::path_segment(&data, "room_code")?;
        if room_code.trim().to_uppercase() == NEW_EYE_ROOM_CODE {
            return Err(ArcError::new(
                "NEWEYE room code hit, the client built-in special room will be entered.",
            )
            .with_code(1299)
            .status(400));
        }
        if config().linkplay_host.is_empty() {
            return Err(linkplay_unavailable());
        }
        let user_id = auth_user(&data).await?;
        let song_map = client_song_map(&data);
        let song_map_entries = song_map.as_object().map(|m| m.len()).unwrap_or(0);
        let end_point = endpoint_of(&data);
        log::info!(
            "Multiplayer room join `{room_code}` requested by user {user_id} (clientSongMap entries {song_map_entries})"
        );
        crate::db::with_conn(move |tx| {
            Box::pin(async move {
                let mut player = Player::from_user(tx, user_id).await?;
                player.set_client_song_map(&song_map);
                let mut remote = RemoteMultiPlayer::default();
                remote.join_room(&room_code, &player).await?;
                let mut r = remote.to_dict();
                r["endPoint"] = json!(end_point);
                r["port"] = json!(config().linkplay_udp_port);
                log::debug!(
                    "Multiplayer room join response: {}",
                    sanitized_response(&r)
                );
                Ok(Some(r))
            })
        })
        .await
    })
    .await
}

pub async fn multiplayer_update(req: Request) -> Response {
    handle(req, |data| async move {
        if config().linkplay_host.is_empty() {
            return Err(linkplay_unavailable());
        }
        let user_id = auth_user(&data).await?;
        let token = data
            .json
            .as_ref()
            .and_then(|v| v.get("token"))
            .and_then(|v| match v {
                Value::Number(n) => n.as_i64(),
                Value::String(s) => s.parse().ok(),
                _ => None,
            })
            .unwrap_or(0);
        let end_point = endpoint_of(&data);
        log::debug!("Multiplayer room update requested by user {user_id} (token {token})");
        crate::db::with_conn(move |tx| {
            Box::pin(async move {
                let mut player = Player::from_user(tx, user_id).await?;
                player.token = token;
                let mut remote = RemoteMultiPlayer::default();
                remote.update_room(&player).await?;
                let mut r = remote.to_dict();
                r["endPoint"] = json!(end_point);
                r["port"] = json!(config().linkplay_udp_port);
                log::debug!(
                    "Multiplayer room update response: {}",
                    sanitized_response(&r)
                );
                Ok(Some(r))
            })
        })
        .await
    })
    .await
}

pub async fn room_invite(
    axum::extract::Path(params): axum::extract::Path<std::collections::HashMap<String, String>>,
    req: Request,
) -> Response {
    super::handle_path(axum::extract::Path(params), req, |data| async move {
        if config().linkplay_host.is_empty() {
            return Err(linkplay_unavailable());
        }
        let room_code = super::user::path_segment(&data, "room_code")?;
        let user_id = auth_user(&data).await?;
        let other_user_id = data.form_i64("to", None).unwrap_or(0);
        log::info!(
            "Multiplayer invite in room `{room_code}` from user {user_id} to {other_user_id}"
        );

        let mut remote = RemoteMultiPlayer::default();
        let room = remote.select_room(Some(&room_code), None).await?;
        let share_token = room
            .get("share_token")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();

        crate::db::with_conn(move |tx| {
            Box::pin(async move {
                let mut sender = UserInfo::new(user_id);
                sender.select_user_about_link_play(tx).await?;
                let mut receiver = UserInfo::new(other_user_id);
                let _ = &mut receiver;
                let n = room_invite_from_sender(
                    sender.user_id,
                    &sender.name,
                    other_user_id,
                    &share_token,
                );
                n.insert(tx).await?;
                Ok(Some(json!({})))
            })
        })
        .await
    })
    .await
}

pub async fn room_status(req: Request) -> Response {
    handle(req, |data| async move {
        if config().linkplay_host.is_empty() {
            return Err(linkplay_unavailable());
        }
        let user_id = auth_user(&data).await?;
        let share_token = data.form_opt("shareToken").unwrap_or("").to_string();
        log::debug!("Multiplayer room status lookup by user {user_id} (shareToken {share_token})");
        let mut remote = RemoteMultiPlayer::default();
        let room = remote.select_room(None, Some(&share_token)).await?;
        let room_code = room
            .get("room_code")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        Ok(Some(json!({"roomId": room_code})))
    })
    .await
}

pub async fn matchmaking_join(req: Request) -> Response {
    handle(req, |data| async move {
        if config().linkplay_host.is_empty() {
            return Err(linkplay_unavailable());
        }
        let user_id = auth_user(&data).await?;
        let song_map = client_song_map(&data);
        let end_point = endpoint_of(&data);
        log::info!("Matchmaking join requested by user {user_id}");

        let player = crate::db::with_conn(move |tx| {
            Box::pin(async move {
                let mut loaded = Player::from_user(tx, user_id).await?;
                loaded.set_client_song_map(&song_map);
                Ok(loaded)
            })
        })
        .await?;

        MatchStore::init_player(player);

        match MatchStore::match_player(user_id).await? {
            None => Ok(Some(json!({"userId": user_id, "status": 2}))),
            Some(mut r) => {
                r["endPoint"] = json!(end_point);
                r["port"] = json!(config().linkplay_udp_port);
                Ok(Some(r))
            }
        }
    })
    .await
}

pub async fn matchmaking_status(req: Request) -> Response {
    handle(req, |data| async move {
        if config().linkplay_host.is_empty() {
            return Err(linkplay_unavailable());
        }
        let user_id = auth_user(&data).await?;
        let end_point = endpoint_of(&data);
        log::debug!("Matchmaking status poll by user {user_id}");
        match MatchStore::match_player(user_id).await? {
            None => Ok(Some(json!({"userId": user_id, "status": 0}))),
            Some(mut r) => {
                r["endPoint"] = json!(end_point);
                r["port"] = json!(config().linkplay_udp_port);
                Ok(Some(r))
            }
        }
    })
    .await
}

pub async fn matchmaking_leave(req: Request) -> Response {
    handle(req, |data| async move {
        if config().linkplay_host.is_empty() {
            return Err(linkplay_unavailable());
        }
        let user_id = auth_user(&data).await?;
        MatchStore::clear_player(user_id);
        Ok(Some(json!({})))
    })
    .await
}
