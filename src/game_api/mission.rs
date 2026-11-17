//! server/mission.py routes.

use axum::extract::Request;
use axum::response::Response;
use serde_json::{json, Value};

use crate::core::mission::{mission_def, user_claim_mission, user_clear_mission};
use crate::core::user::UserInfo;
use crate::error::ArcError;

use super::{auth_user, handle, RequestData};

fn parse_mission_form(data: &RequestData) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 1;
    while let Some(v) = data.form_opt(&format!("mission_{i}")) {
        out.push(v.to_string());
        i += 1;
    }
    out
}

pub async fn mission_clear(req: Request) -> Response {
    handle(req, |data| async move {
        let missions = parse_mission_form(&data);
        let user_id = auth_user(&data).await?;
        crate::db::with_conn(move |tx| {
            Box::pin(async move {
                let mut r = Vec::new();
                for (i, mission_id) in missions.iter().enumerate() {
                    if mission_def(mission_id).is_none() {
                        return Err(ArcError::no_data(format!(
                            "Mission `{mission_id}` not found"
                        )));
                    }
                    let mut d = user_clear_mission(tx, user_id, mission_id).await?;
                    d["request_id"] = json!(i + 1);
                    r.push(d);
                }
                Ok(Some(json!({"missions": r})))
            })
        })
        .await
    })
    .await
}

pub async fn mission_claim(req: Request) -> Response {
    handle(req, |data| async move {
        let missions = parse_mission_form(&data);
        let user_id = auth_user(&data).await?;
        crate::db::with_conn(move |tx| {
            Box::pin(async move {
                let mut user = UserInfo::new(user_id);
                let mut r = Vec::new();
                for (i, mission_id) in missions.iter().enumerate() {
                    if mission_def(mission_id).is_none() {
                        return Err(ArcError::no_data(format!(
                            "Mission `{mission_id}` not found"
                        )));
                    }
                    let mut d = user_claim_mission(tx, user_id, mission_id).await?;
                    d["request_id"] = json!(i + 1);
                    r.push(d);
                }
                let user_dict = user.to_dict(tx).await?;
                Ok(Some(json!({
                    "missions": r,
                    "user": user_dict,
                })))
            })
        })
        .await
    })
    .await
}

#[allow(dead_code)]
fn _v(_: Value) {}
