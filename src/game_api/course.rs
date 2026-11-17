//! server/course.py routes.

use axum::extract::Request;
use axum::response::Response;
use serde_json::{json, Value};

use crate::constant::COURSE_STAMINA_COST;
use crate::core::course::UserCourseList;
use crate::core::item::{Item, ItemType};
use crate::core::user::UserInfo;

use super::{auth_user, handle};

pub async fn course_me(req: Request) -> Response {
    handle(req, |data| async move {
        let user_id = auth_user(&data).await?;
        crate::db::with_conn(move |tx| {
            Box::pin(async move {
                let user = UserInfo::new(user_id);
                let mut core = Item {
                    item_type: ItemType::Core,
                    item_id: "core_course_skip_purchase".into(),
                    amount: 0,
                    is_available: true,
                };
                core.select_user_item(tx, user_id).await?;
                let courses = UserCourseList::select_all(tx, user_id).await?;
                let list = UserCourseList::to_dict_list(&courses);
                let _ = &user;
                Ok(Some(json!({
                    "courses": list,
                    "stamina_cost": COURSE_STAMINA_COST,
                    "course_skip_purchase_ticket": core.amount,
                })))
            })
        })
        .await
    })
    .await
}

#[allow(dead_code)]
fn _v(_: Value) {}
