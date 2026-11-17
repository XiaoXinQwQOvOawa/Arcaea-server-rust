//! Cloud save data, ported from core/save.py.

use serde_json::{json, Value};
use sqlx::{MySql, Transaction};

use crate::config::config;
use crate::constant::{FINALE_SWITCH, STICKER_UNLOCK_KEYS};
use crate::error::{ArcError, ArcResult};
use crate::util::{md5_str, now_millis};

use super::download::{has_idx, has_songlist};

pub type Conn<'a> = &'a mut Transaction<'static, MySql>;

#[derive(Debug, Clone, Default)]
pub struct SaveData {
    pub scores_data: Vec<Value>,
    pub clearlamps_data: Vec<Value>,
    pub clearedsongs_data: Vec<Value>,
    pub unlocklist_data: Vec<Value>,
    pub installid_data: String,
    pub devicemodelname_data: String,
    pub story_data: Vec<Value>,
    pub created_at: i64,
    pub finalestate_data: String,
}

impl SaveData {
    pub fn filter_unindexed_scores(&mut self) {
        if !has_songlist() {
            return;
        }
        let keep = |item: &Value| -> bool {
            if !item.is_object() {
                return true;
            }
            match item.get("song_id").and_then(|v| v.as_str()) {
                Some(song_id) => has_idx(song_id),
                None => true,
            }
        };
        self.scores_data.retain(keep);
        self.clearlamps_data.retain(keep);
    }

    pub fn to_dict(&mut self, user_id: i64) -> Value {
        self.filter_unindexed_scores();
        json!({
            "user_id": user_id,
            "story": { "": self.story_data },
            "devicemodelname": { "val": self.devicemodelname_data },
            "installid": { "val": self.installid_data },
            "unlocklist": { "": self.unlocklist_data },
            "clearedsongs": { "": self.clearedsongs_data },
            "clearlamps": { "": self.clearlamps_data },
            "scores": { "": self.scores_data },
            "version": { "val": 1 },
            "createdAt": self.created_at,
            "finalestate": { "val": self.finalestate_data },
        })
    }

    fn parse_entries(text: Option<&str>) -> Vec<Value> {
        text.and_then(|t| serde_json::from_str::<Value>(t).ok())
            .and_then(|v| v.get("").cloned())
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default()
    }

    fn parse_val(text: Option<&str>) -> String {
        text.and_then(|t| serde_json::from_str::<Value>(t).ok())
            .and_then(|v| v.get("val").cloned())
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_default()
    }

    /// SaveData.select_all
    pub async fn select_all(&mut self, conn: Conn<'_>, user_id: i64) -> ArcResult<()> {
        let row: Option<(
            i64,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<i64>,
            Option<String>,
        )> = sqlx::query_as("select * from user_save where user_id=?")
            .bind(user_id)
            .fetch_optional(&mut **conn)
            .await?;
        if let Some((
            _,
            scores,
            clearlamps,
            clearedsongs,
            unlocklist,
            installid,
            devicemodelname,
            story,
            created_at,
            finalestate,
        )) = row
        {
            self.scores_data = Self::parse_entries(scores.as_deref());
            self.clearlamps_data = Self::parse_entries(clearlamps.as_deref());
            self.clearedsongs_data = Self::parse_entries(clearedsongs.as_deref());
            self.unlocklist_data = Self::parse_entries(unlocklist.as_deref());
            self.installid_data = Self::parse_val(installid.as_deref());
            self.devicemodelname_data = Self::parse_val(devicemodelname.as_deref());
            self.story_data = Self::parse_entries(story.as_deref());
            self.created_at = created_at.unwrap_or(0);
            self.finalestate_data = finalestate.unwrap_or_default();
        }

        self.filter_unindexed_scores();

        if config().save_full_unlock {
            self.installid_data = "0fcec8ed-7b62-48e2-9d61-55041a22b123".into();
            for i in self.story_data.iter_mut() {
                if let Some(obj) = i.as_object_mut() {
                    obj.insert("c".into(), json!(true));
                    obj.insert("r".into(), json!(true));
                }
            }
            for i in self.unlocklist_data.iter_mut() {
                let Some(key) = i
                    .get("unlock_key")
                    .and_then(|v| v.as_str())
                    .map(str::to_string)
                else {
                    continue;
                };
                let complete = if key.ends_with("101") {
                    100
                } else if key.starts_with("aegleseeker|2|3|") {
                    10
                } else if key == "saikyostronger|2|3|einherjar|2" {
                    6
                } else if key == "saikyostronger|2|3|laqryma|2"
                    || (key.len() >= 5 && &key[key.len() - 5..key.len() - 2] == "109")
                {
                    3
                } else if key.ends_with("112") {
                    999
                } else {
                    1
                };
                i["complete"] = json!(complete);
            }

            // link play sticker unlock keys
            for k in STICKER_UNLOCK_KEYS {
                self.unlocklist_data
                    .push(json!({"unlock_key": k, "complete": 1}));
            }

            let mut parts: Vec<String> = vec!["0".into(), "100".into()];
            for (i, pair) in FINALE_SWITCH.iter().enumerate() {
                let v = if [64, 65, 66, 71].contains(&i) {
                    pair.0
                } else {
                    pair.1
                };
                parts.push(v.to_string());
            }
            parts.push("1337".into());
            self.finalestate_data = parts.join("|");
        }
        Ok(())
    }

    /// SaveData.update_all
    pub async fn update_all(&mut self, conn: Conn<'_>, user_id: i64) -> ArcResult<()> {
        self.filter_unindexed_scores();
        self.created_at = now_millis();
        sqlx::query("REPLACE INTO user_save values(?,?,?,?,?,?,?,?,?,?)")
            .bind(user_id)
            .bind(json!({"": self.scores_data}).to_string())
            .bind(json!({"": self.clearlamps_data}).to_string())
            .bind(json!({"": self.clearedsongs_data}).to_string())
            .bind(json!({"": self.unlocklist_data}).to_string())
            .bind(json!({"val": self.installid_data}).to_string())
            .bind(json!({"val": self.devicemodelname_data}).to_string())
            .bind(json!({"": self.story_data}).to_string())
            .bind(self.created_at)
            .bind(&self.finalestate_data)
            .execute(&mut **conn)
            .await?;
        Ok(())
    }

    /// SaveData.select_scores (scores_data + clearlamps_data only).
    pub async fn select_scores(&mut self, conn: Conn<'_>, user_id: i64) -> ArcResult<()> {
        let row: Option<(Option<String>, Option<String>)> =
            sqlx::query_as("select scores_data, clearlamps_data from user_save where user_id=?")
                .bind(user_id)
                .fetch_optional(&mut **conn)
                .await?;
        let (scores, clearlamps) = row
            .ok_or_else(|| ArcError::no_data(format!("User `{user_id}` has no cloud save data")))?;
        self.scores_data = Self::parse_entries(scores.as_deref());
        self.clearlamps_data = Self::parse_entries(clearlamps.as_deref());
        self.filter_unindexed_scores();
        Ok(())
    }

    /// SaveData.set_value: verify md5 and parse a client field.
    pub fn set_value(
        &mut self,
        key: &str,
        value: Option<&str>,
        checksum: Option<&str>,
    ) -> ArcResult<()> {
        let Some(value) = value.filter(|v| !v.is_empty()) else {
            return Ok(());
        };
        let checksum = checksum.unwrap_or_default();
        let known = [
            "scores_data",
            "clearlamps_data",
            "clearedsongs_data",
            "unlocklist_data",
            "installid_data",
            "devicemodelname_data",
            "story_data",
            "finalestate_data",
        ];
        if !known.contains(&key) {
            return Err(ArcError::input(format!(
                "Property `{key}` is not found in the instance of `SaveData` class."
            )));
        }
        if md5_str(value) != checksum {
            return Err(ArcError::input("Hash value of cloud save data mismatches."));
        }
        let parsed: Value = serde_json::from_str(value)?;
        match key {
            "installid_data" => {
                self.installid_data = parsed
                    .get("val")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string()
            }
            "devicemodelname_data" => {
                self.devicemodelname_data = parsed
                    .get("val")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string()
            }
            "finalestate_data" => {
                self.finalestate_data = parsed
                    .get("val")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string()
            }
            _ => {
                let arr = parsed
                    .get("")
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default();
                match key {
                    "scores_data" => self.scores_data = arr,
                    "clearlamps_data" => self.clearlamps_data = arr,
                    "clearedsongs_data" => self.clearedsongs_data = arr,
                    "unlocklist_data" => self.unlocklist_data = arr,
                    "story_data" => self.story_data = arr,
                    _ => {}
                }
                if key == "scores_data" || key == "clearlamps_data" {
                    self.filter_unindexed_scores();
                }
            }
        }
        Ok(())
    }
}
