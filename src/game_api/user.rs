//! server/user.py routes.

use std::collections::HashMap;

use axum::extract::{Path, Request};
use axum::response::Response;
use serde_json::{json, Value};

use crate::config::config;
use crate::core::character::CharacterCore;
use crate::core::item::{Item, ItemType};
use crate::core::save::SaveData;
use crate::core::user::{
    register as user_register, set_register_email, set_register_name, set_register_password,
    user_full_unlock, FullUnlockFeature, UserInfo,
};
use crate::error::{ArcError, ArcResult};

use super::{auth_user, handle, handle_path, header_check, RequestData};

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

pub async fn register(req: Request) -> Response {
    handle(req, |data| async move {
        header_check(&data).await?;
        let name = data.form_req("name")?.to_string();
        let password = data.form_req("password")?.to_string();
        let email = data.form_req("email")?.to_string();
        let device_id = data
            .form_opt("device_id")
            .unwrap_or("low_version")
            .to_string();
        let marketing = data
            .form_opt("is_allow_marketing_email")
            .map(|v| v == "true")
            .unwrap_or(false);
        let ip = data.remote_ip.clone();

        let r = crate::db::with_conn_locked(move |tx| {
            Box::pin(async move {
                let name = set_register_name(tx, &name).await?;
                let password = set_register_password(&password)?;
                let email = set_register_email(tx, &email).await?;
                let _user_id = user_register(
                    tx,
                    &name,
                    &password,
                    &email,
                    Some(&device_id),
                    Some(&ip),
                    marketing,
                )
                .await?;
                let (uid, token) =
                    crate::core::user::login(tx, &name, &password, &device_id, &ip).await?;
                log::info!("New user `{uid}` registered");
                Ok(Some(json!({
                    "user_id": uid,
                    "access_token": token,
                })))
            })
        })
        .await?;
        Ok(r)
    })
    .await
}

pub async fn user_me(req: Request) -> Response {
    handle(req, |data| async move {
        with_user(&data, |tx, user_id| {
            Box::pin(async move {
                let mut u = UserInfo::new(user_id);
                Ok(Some(u.to_dict(tx).await?))
            })
        })
        .await
    })
    .await
}

/// Used by /compose/aggregate.
pub async fn user_me_inner(data: &RequestData, user_id: Option<i64>) -> ArcResult<Option<Value>> {
    let user_id = match user_id {
        Some(u) => u,
        None => auth_user(data).await?,
    };
    crate::db::with_conn(move |tx| {
        Box::pin(async move {
            let mut u = UserInfo::new(user_id);
            Ok(Some(u.to_dict(tx).await?))
        })
    })
    .await
}

pub async fn toggle_invasion(req: Request) -> Response {
    handle(req, |data| async move {
        with_user(&data, |tx, user_id| {
            Box::pin(async move {
                let mut u = UserInfo::new(user_id);
                u.toggle_invasion(tx).await?;
                Ok(Some(json!({
                    "user_id": u.user_id,
                    "insight_state": u.insight_state,
                })))
            })
        })
        .await
    })
    .await
}

pub async fn character_change(req: Request) -> Response {
    handle(req, |data| async move {
        let character = data.form_i64("character", Some(0)).unwrap_or(0);
        let skill_sealed = data.form_bool("skill_sealed", false);
        with_user(&data, move |tx, user_id| {
            Box::pin(async move {
                let mut u = UserInfo::new(user_id);
                u.change_character(tx, character, skill_sealed).await?;
                Ok(Some(json!({
                    "user_id": u.user_id,
                    "character": u.character.character_id,
                })))
            })
        })
        .await
    })
    .await
}

pub async fn character_toggle_uncap(
    Path(params): Path<HashMap<String, String>>,
    req: Request,
) -> Response {
    handle_path(Path(params), req, |data| async move {
        let character_id = path_i64(&data, "character_id")?;
        with_user(&data, move |tx, user_id| {
            Box::pin(async move {
                let _u = UserInfo::new(user_id);
                let full = user_full_unlock(tx, user_id, FullUnlockFeature::Character).await;
                let mut ch = CharacterCore::new(character_id);
                ch.change_uncap_override(tx, user_id, full).await?;
                ch.select_character_info(tx, user_id, full).await?;
                Ok(Some(json!({
                    "user_id": user_id,
                    "character": [ch.to_game_dict()],
                })))
            })
        })
        .await
    })
    .await
}

pub async fn character_first_uncap(
    Path(params): Path<HashMap<String, String>>,
    req: Request,
) -> Response {
    handle_path(Path(params), req, |data| async move {
        let character_id = path_i64(&data, "character_id")?;
        with_user(&data, move |tx, user_id| {
            Box::pin(async move {
                let u = UserInfo::new(user_id);
                let full = user_full_unlock(tx, user_id, FullUnlockFeature::Character).await;
                let mut ch = CharacterCore::new(character_id);
                ch.select_character_info(tx, user_id, full).await?;
                ch.character_uncap(tx, user_id, full).await?;
                let cores = u.cores(tx).await?;
                Ok(Some(json!({
                    "user_id": user_id,
                    "character": [ch.to_game_dict()],
                    "cores": cores,
                })))
            })
        })
        .await
    })
    .await
}

pub async fn character_exp(Path(params): Path<HashMap<String, String>>, req: Request) -> Response {
    handle_path(Path(params), req, |data| async move {
        let character_id = path_i64(&data, "character_id")?;
        let amount = data.form_i64("amount", Some(0)).unwrap_or(0);
        with_user(&data, move |tx, user_id| {
            Box::pin(async move {
                let u = UserInfo::new(user_id);
                let full = user_full_unlock(tx, user_id, FullUnlockFeature::Character).await;
                let mut ch = CharacterCore::new(character_id);
                ch.select_character_info(tx, user_id, full).await?;
                let core = Item {
                    item_type: ItemType::Core,
                    item_id: "core_generic".into(),
                    amount: -amount,
                    is_available: true,
                };
                ch.upgrade_by_core(tx, user_id, full, &core).await?;
                let cores = u.cores(tx).await?;
                Ok(Some(json!({
                    "user_id": user_id,
                    "character": [ch.to_game_dict()],
                    "cores": cores,
                })))
            })
        })
        .await
    })
    .await
}

pub async fn cloud_get(req: Request) -> Response {
    handle(req, |data| async move {
        with_user(&data, |tx, user_id| {
            Box::pin(async move {
                let mut save = SaveData::default();
                save.select_all(tx, user_id).await?;
                Ok(Some(save.to_dict(user_id)))
            })
        })
        .await
    })
    .await
}

pub async fn cloud_post(req: Request) -> Response {
    handle(req, |data| async move {
        let fields: Vec<(&'static str, Option<String>, Option<String>)> = vec![
            (
                "scores_data",
                data.form_opt("scores_data").map(str::to_string),
                data.form_opt("scores_checksum").map(str::to_string),
            ),
            (
                "clearlamps_data",
                data.form_opt("clearlamps_data").map(str::to_string),
                data.form_opt("clearlamps_checksum").map(str::to_string),
            ),
            (
                "clearedsongs_data",
                data.form_opt("clearedsongs_data").map(str::to_string),
                data.form_opt("clearedsongs_checksum").map(str::to_string),
            ),
            (
                "unlocklist_data",
                data.form_opt("unlocklist_data").map(str::to_string),
                data.form_opt("unlocklist_checksum").map(str::to_string),
            ),
            (
                "installid_data",
                data.form_opt("installid_data").map(str::to_string),
                data.form_opt("installid_checksum").map(str::to_string),
            ),
            (
                "devicemodelname_data",
                data.form_opt("devicemodelname_data").map(str::to_string),
                data.form_opt("devicemodelname_checksum")
                    .map(str::to_string),
            ),
            (
                "story_data",
                data.form_opt("story_data").map(str::to_string),
                data.form_opt("story_checksum").map(str::to_string),
            ),
            (
                "finalestate_data",
                data.form_opt("finalestate_data").map(str::to_string),
                data.form_opt("finalestate_checksum").map(str::to_string),
            ),
        ];
        with_user(&data, move |tx, user_id| {
            Box::pin(async move {
                let mut save = SaveData::default();
                for (key, value, checksum) in &fields {
                    save.set_value(key, value.as_deref(), checksum.as_deref())?;
                }
                save.update_all(tx, user_id).await?;
                Ok(Some(json!({"user_id": user_id})))
            })
        })
        .await
    })
    .await
}

pub async fn profile_post(req: Request) -> Response {
    handle(req, |data| async move {
        let is_public = data.form_bool("is_profile_public", false);
        let banner = data.form_opt("banner").map(str::to_string);
        let sc1 = data.form_i64("sc_char_1", Some(-1)).unwrap_or(-1);
        let sc2 = data.form_i64("sc_char_2", Some(-1)).unwrap_or(-1);
        let sc3 = data.form_i64("sc_char_3", Some(-1)).unwrap_or(-1);
        let has_banner = data.form_opt("banner").is_some();
        with_user(&data, move |tx, user_id| {
            Box::pin(async move {
                let mut u = UserInfo::new(user_id);
                u.select_user_about_profile(tx).await?;
                u.change_profile(
                    tx,
                    Some(is_public),
                    if has_banner { banner.as_deref() } else { None },
                    Some(vec![sc1, sc2, sc3]),
                )
                .await?;
                Ok(Some(json!({
                    "is_profile_public": u.is_profile_public,
                    "showcase_characters": u.showcase_characters,
                    "world_unlock": "",
                    "custom_banner": u.custom_banner,
                })))
            })
        })
        .await
    })
    .await
}

pub async fn sys_set(Path(params): Path<HashMap<String, String>>, req: Request) -> Response {
    handle_path(Path(params), req, |data| async move {
        let set_arg = path_segment(&data, "set_arg")?;
        let value = data.form_req("value")?.to_string();
        with_user(&data, move |tx, user_id| {
            Box::pin(async move {
                let mut u = UserInfo::new(user_id);
                if set_arg == "favorite_character" {
                    let id: i64 = value
                        .parse()
                        .map_err(|_| ArcError::input("Invalid character id."))?;
                    u.change_favorite_character(tx, id).await?;
                } else if [
                    "is_hide_rating",
                    "max_stamina_notification_enabled",
                    "mp_notification_enabled",
                    "is_allow_marketing_email",
                ]
                .contains(&set_arg.as_str())
                {
                    let b = value == "true";
                    u.update_user_column(tx, &set_arg, json!(b)).await?;
                }
                Ok(Some(u.to_dict(tx).await?))
            })
        })
        .await
    })
    .await
}

pub async fn user_delete(req: Request) -> Response {
    handle(req, |data| async move {
        if !config().allow_self_account_delete {
            return Err(ArcError::new("Cannot delete the account.")
                .with_code(151)
                .status(404));
        }
        let user_id = auth_user(&data).await?;
        crate::core::operation::run_operation("delete_one_user", &json!({"user_id": user_id}))
            .await?;
        Ok(Some(json!({"user_id": user_id})))
    })
    .await
}

pub async fn email_resend_verify(req: Request) -> Response {
    handle(req, |data| async move {
        header_check(&data).await?;
        Err(ArcError::new("Email verification unavailable.")
            .with_code(151)
            .status(404))
    })
    .await
}

pub async fn email_verify(req: Request) -> Response {
    handle(req, |data| async move {
        header_check(&data).await?;
        Err(ArcError::new("Email verification unavailable.")
            .with_code(151)
            .status(404))
    })
    .await
}

// ---- path helpers ----

/// Extract a numeric path parameter. The original path is preserved in
/// `data.path_params` by the router wrappers below.
pub fn path_i64(data: &RequestData, name: &str) -> ArcResult<i64> {
    data.path_params
        .get(name)
        .and_then(|v| v.parse().ok())
        .ok_or_else(|| ArcError::new(format!("Invalid path parameter `{name}`")).status(404))
}

pub fn path_segment(data: &RequestData, name: &str) -> ArcResult<String> {
    data.path_params
        .get(name)
        .cloned()
        .ok_or_else(|| ArcError::new(format!("Invalid path parameter `{name}`")).status(404))
}
