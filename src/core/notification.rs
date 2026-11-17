//! Notifications (link play invites), ported from core/notification.py.

use serde_json::{json, Value};
use sqlx::{MySql, Transaction};

use crate::config::config;
use crate::util::now_millis;

pub type Conn<'a> = &'a mut Transaction<'static, MySql>;

pub struct Notification {
    pub notification_type: String,
    pub receiver_id: i64,
    pub sender_id: i64,
    pub sender_name: String,
    pub timestamp: i64,
    pub content: String,
}

impl Notification {
    pub fn is_expired(&self) -> bool {
        now_millis() - self.timestamp > config().notification_expire_time
    }

    pub fn to_dict(&self) -> Value {
        json!({
            "sender": self.sender_name,
            "type": self.notification_type,
            "shareToken": self.content,
            "sendTs": self.timestamp,
        })
    }

    /// Notification.insert — respects the receiver setting.
    pub async fn insert(&self, conn: Conn<'_>) -> ArcResultShim {
        let row: Option<(Option<i64>,)> =
            sqlx::query_as("select mp_notification_enabled from user where user_id = ?")
                .bind(self.receiver_id)
                .fetch_optional(&mut **conn)
                .await?;
        let enabled = row.map(|r| r.0.unwrap_or(1) != 0).unwrap_or(false);
        if !enabled {
            return Ok(());
        }

        let max_row: Option<(Option<i64>,)> =
            sqlx::query_as("select max(id) from notification where user_id = ?")
                .bind(self.receiver_id)
                .fetch_optional(&mut **conn)
                .await?;
        let next_id = match max_row.and_then(|r| r.0) {
            Some(v) => v + 1,
            None => 0,
        };

        sqlx::query("insert into notification values (?, ?, ?, ?, ?, ?, ?)")
            .bind(self.receiver_id)
            .bind(next_id)
            .bind(&self.notification_type)
            .bind(&self.content)
            .bind(self.sender_id)
            .bind(&self.sender_name)
            .bind(self.timestamp)
            .execute(&mut **conn)
            .await?;
        Ok(())
    }
}

type ArcResultShim = crate::error::ArcResult<()>;

/// RoomInviteNotification::from_sender
pub fn room_invite_from_sender(
    sender_id: i64,
    sender_name: &str,
    receiver_id: i64,
    share_token: &str,
) -> Notification {
    Notification {
        notification_type: "room_inv".into(),
        receiver_id,
        sender_id,
        sender_name: sender_name.to_string(),
        timestamp: now_millis(),
        content: share_token.to_string(),
    }
}

/// NotificationFactory.get_notification: fetch + delete.
pub async fn get_notification(conn: Conn<'_>, user_id: i64) -> crate::error::ArcResult<Vec<Value>> {
    let rows: Vec<(String, Option<String>, Option<i64>, Option<String>, Option<i64>)> =
        sqlx::query_as(
            "select type, content, sender_user_id, sender_name, timestamp from notification where user_id = ?",
        )
        .bind(user_id)
        .fetch_all(&mut **conn)
        .await?;

    let mut out = Vec::new();
    for (n_type, content, sender_id, sender_name, timestamp) in rows {
        if n_type == "room_inv" {
            let n = Notification {
                notification_type: n_type,
                receiver_id: user_id,
                sender_id: sender_id.unwrap_or(0),
                sender_name: sender_name.unwrap_or_default(),
                timestamp: timestamp.unwrap_or(0),
                content: content.unwrap_or_default(),
            };
            if !n.is_expired() {
                out.push(n.to_dict());
            }
        }
    }

    sqlx::query("delete from notification where user_id = ?")
        .bind(user_id)
        .execute(&mut **conn)
        .await?;
    Ok(out)
}
