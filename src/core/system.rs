//! Game info, ported from core/system.py.

use serde_json::{json, Value};

use crate::config::config;
use crate::constant::{level_steps, CORE_EXP, MAX_STAMINA, STAMINA_RECOVER_TICK};
use crate::util::now_millis;

pub struct GameInfo;

impl GameInfo {
    pub fn to_dict() -> Value {
        let steps = level_steps();
        let mut level_list: Vec<(i64, i64)> = steps.iter().map(|(k, v)| (*k, *v)).collect();
        level_list.sort_by_key(|x| x.0);
        json!({
            "max_stamina": MAX_STAMINA,
            "stamina_recover_tick": STAMINA_RECOVER_TICK,
            "core_exp": CORE_EXP,
            "curr_ts": now_millis(),
            "level_steps": level_list.iter().map(|(l, e)| json!({"level": l, "level_exp": e})).collect::<Vec<_>>(),
            "world_ranking_enabled": config().enable_world_rank,
            "is_byd_chapter_unlocked": true,
        })
    }
}
