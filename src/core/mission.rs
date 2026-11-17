//! Missions, ported from core/mission.py.

use serde_json::{json, Value};
use sqlx::{MySql, Transaction};

use crate::error::{ArcError, ArcResult};

use super::character::level_exp;
use super::item::{Item, ItemType};

pub type Conn<'a> = &'a mut Transaction<'static, MySql>;

pub struct MissionDef {
    pub mission_id: &'static str,
    pub items: &'static [(&'static str, i64)], // (type, amount)
}

const FRAG: &str = "fragment";
const CORE: &str = "core_generic";

/// MISSION_DICT from core/mission.py (subclass items).
pub const MISSION_DEFS: &[MissionDef] = &[
    MissionDef {
        mission_id: "mission_1_1_tutorial",
        items: &[(FRAG, 10)],
    },
    MissionDef {
        mission_id: "mission_1_2_clearsong",
        items: &[(FRAG, 10)],
    },
    MissionDef {
        mission_id: "mission_1_3_settings",
        items: &[(FRAG, 10)],
    },
    MissionDef {
        mission_id: "mission_1_4_allsongsview",
        items: &[(FRAG, 10)],
    },
    MissionDef {
        mission_id: "mission_1_5_fragunlock",
        items: &[(CORE, 1)],
    },
    MissionDef {
        mission_id: "mission_1_end",
        items: &[(FRAG, 100)],
    },
    MissionDef {
        mission_id: "mission_2_1_account",
        items: &[(FRAG, 20)],
    },
    MissionDef {
        mission_id: "mission_2_2_profile",
        items: &[(FRAG, 20)],
    },
    MissionDef {
        mission_id: "mission_2_3_partner",
        items: &[(FRAG, 20)],
    },
    MissionDef {
        mission_id: "mission_2_4_usestamina",
        items: &[(CORE, 1)],
    },
    MissionDef {
        mission_id: "mission_2_5_prologuestart",
        items: &[(CORE, 1)],
    },
    MissionDef {
        mission_id: "mission_2_end",
        items: &[(CORE, 3)],
    },
    MissionDef {
        mission_id: "mission_3_1_prsclear",
        items: &[(FRAG, 50)],
    },
    MissionDef {
        mission_id: "mission_3_2_etherdrop",
        items: &[("stamina", 2)],
    },
    MissionDef {
        mission_id: "mission_3_3_step50",
        items: &[(FRAG, 50)],
    },
    MissionDef {
        mission_id: "mission_3_4_frag60",
        items: &[("stamina", 2)],
    },
    MissionDef {
        mission_id: "mission_3_end",
        items: &[("stamina", 6)],
    },
    MissionDef {
        mission_id: "mission_4_1_exgrade",
        items: &[(FRAG, 100)],
    },
    MissionDef {
        mission_id: "mission_4_2_potential350",
        items: &[("stamina", 2)],
    },
    MissionDef {
        mission_id: "mission_4_3_twomaps",
        items: &[(FRAG, 100)],
    },
    MissionDef {
        mission_id: "mission_4_4_worldsongunlock",
        items: &[(CORE, 3)],
    },
    MissionDef {
        mission_id: "mission_4_5_prologuefinish",
        items: &[("stamina", 2)],
    },
    MissionDef {
        mission_id: "mission_4_end",
        items: &[("world_song", 1)],
    }, // innocence
    MissionDef {
        mission_id: "mission_5_1_songgrouping",
        items: &[(FRAG, 50)],
    },
    MissionDef {
        mission_id: "mission_5_2_partnerlv12",
        items: &[(FRAG, 250)],
    },
    MissionDef {
        mission_id: "mission_5_3_cores",
        items: &[(CORE, 3)],
    },
    MissionDef {
        mission_id: "mission_5_4_courseclear",
        items: &[(CORE, 3)],
    },
    MissionDef {
        mission_id: "mission_5_end",
        items: &[("pick_ticket", 1)],
    },
];

pub fn mission_def(mission_id: &str) -> Option<&'static MissionDef> {
    MISSION_DEFS.iter().find(|m| m.mission_id == mission_id)
}

fn mission_items(def: &MissionDef) -> ArcResult<Vec<Item>> {
    def.items
        .iter()
        .map(|(t, amount)| {
            let item_type = ItemType::from_str(t)?;
            let item_id = match item_type {
                ItemType::Fragment => "fragment".to_string(),
                ItemType::Core => "core_generic".to_string(),
                _ if def.mission_id == "mission_4_end" => "innocence".to_string(),
                _ => t.to_string(),
            };
            Ok(Item {
                item_type,
                item_id,
                amount: *amount,
                is_available: true,
            })
        })
        .collect()
}

fn status_str(status: i64) -> &'static str {
    match status {
        1 => "inprogress",
        2 => "cleared",
        3 => "prevclaimedfragmission",
        4 => "claimed",
        _ => "locked",
    }
}

pub async fn select_mission_status(
    conn: Conn<'_>,
    user_id: i64,
    mission_id: &str,
) -> ArcResult<i64> {
    let row: Option<(Option<i64>,)> =
        sqlx::query_as("select status from user_mission where user_id=? and mission_id=?")
            .bind(user_id)
            .bind(mission_id)
            .fetch_optional(&mut **conn)
            .await?;
    Ok(row.and_then(|r| r.0).unwrap_or(0))
}

/// Mission.user_clear_mission -> returns mission dict.
pub async fn user_clear_mission(
    conn: Conn<'_>,
    user_id: i64,
    mission_id: &str,
) -> ArcResult<Value> {
    let def = mission_def(mission_id)
        .ok_or_else(|| ArcError::no_data(format!("Mission `{mission_id}` not found")))?;
    sqlx::query("REPLACE INTO user_mission (user_id, mission_id, status) values (?, ?, 2)")
        .bind(user_id)
        .bind(def.mission_id)
        .execute(&mut **conn)
        .await?;
    Ok(json!({
        "mission_id": def.mission_id,
        "status": "cleared",
    }))
}

/// Mission.user_claim_mission -> returns mission dict with items.
pub async fn user_claim_mission(
    conn: Conn<'_>,
    user_id: i64,
    mission_id: &str,
) -> ArcResult<Value> {
    let def = mission_def(mission_id)
        .ok_or_else(|| ArcError::no_data(format!("Mission `{mission_id}` not found")))?;
    let status = select_mission_status(conn, user_id, def.mission_id).await?;
    if status == 4 || status == 1 {
        return Err(ArcError::new("Mission not cleared or already claimed"));
    }
    sqlx::query("REPLACE INTO user_mission (user_id, mission_id, status) values (?, ?, 4)")
        .bind(user_id)
        .bind(def.mission_id)
        .execute(&mut **conn)
        .await?;
    let items = mission_items(def)?;
    for i in &items {
        i.user_claim(conn, user_id).await?;
    }
    Ok(json!({
        "mission_id": def.mission_id,
        "status": "claimed",
        "items": items.iter().map(|i| i.to_dict(false, true)).collect::<Vec<_>>(),
    }))
}

/// UserMissionList.select_all().to_dict_list()
pub async fn select_all_user_missions(conn: Conn<'_>, user_id: i64) -> ArcResult<Vec<Value>> {
    let rows: Vec<(String, Option<i64>)> =
        sqlx::query_as("select mission_id, status from user_mission where user_id=?")
            .bind(user_id)
            .fetch_all(&mut **conn)
            .await?;
    let mut out = Vec::new();
    for (mission_id, status) in rows {
        if mission_def(&mission_id).is_none() {
            continue;
        }
        out.push(json!({
            "mission_id": mission_id,
            "status": status_str(status.unwrap_or(0)),
        }));
    }
    Ok(out)
}

#[allow(dead_code)]
fn _level_exp_ref() -> i64 {
    level_exp(1)
}
