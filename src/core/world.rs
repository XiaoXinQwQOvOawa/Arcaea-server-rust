//! World mode, ported from core/world.py (1265 lines).
//!
//! MapParser/Step/Map/UserMap/Stamina plus the three WorldPlay modes
//! (normal / Beyond / Breached) and every character skill branch.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::OnceLock;

use parking_lot::RwLock;
use serde_json::{json, Map as JsonMap, Value};
use sqlx::{MySql, Transaction};

use crate::config::config;
use crate::constant::{
    AYU_UNCAP_BONUS_PROGRESS, ETO_UNCAP_BONUS_PROGRESS, LUNA_UNCAP_BONUS_PROGRESS, MAX_STAMINA,
    SKILL_FATALIS_WORLD_LOCKED_TIME, SKILL_MIKA_SONGS, STAMINA_RECOVER_TICK,
};
use crate::db::kv::UserKVTable;
use crate::error::{ArcError, ArcResult};
use crate::util::{now_millis, rand_range};

use super::character::CharacterCore;
use super::item::Item;
use super::user::{user_full_unlock, FullUnlockFeature, UserInfo};

pub type Conn<'a> = &'a mut Transaction<'static, MySql>;

// ============================ Stamina ============================

#[derive(Debug, Clone, Default)]
pub struct Stamina {
    pub max_stamina_ts: i64,
    stored_stamina: i64,
    initialized: bool,
}

impl Stamina {
    /// Stamina.set_value(max_stamina_ts, stamina)
    pub fn set_value(&mut self, max_stamina_ts: Option<i64>, stamina: Option<i64>) {
        self.max_stamina_ts = max_stamina_ts.unwrap_or(0);
        // Python: `int(stamina) if stamina else MAX` — 0/None are falsy.
        self.stored_stamina = match stamina {
            Some(v) if v != 0 => v,
            _ => MAX_STAMINA,
        };
        self.initialized = true;
    }

    /// Current stamina computed from the recovery timestamp.
    pub fn stamina(&self) -> i64 {
        let computed = py_round(
            MAX_STAMINA as f64
                - (self.max_stamina_ts - now_millis()) as f64 / STAMINA_RECOVER_TICK as f64,
        );
        if computed >= MAX_STAMINA {
            if self.stored_stamina >= MAX_STAMINA {
                self.stored_stamina
            } else {
                MAX_STAMINA
            }
        } else {
            computed
        }
    }

    /// Stamina setter: recomputes max_stamina_ts.
    pub fn set_stamina_value(&mut self, value: f64) {
        self.stored_stamina = py_round(value);
        self.max_stamina_ts =
            now_millis() - (self.stored_stamina - MAX_STAMINA) * STAMINA_RECOVER_TICK;
        self.initialized = true;
    }
}

/// Python's round(): banker's rounding (round-half-to-even).
pub fn py_round(v: f64) -> i64 {
    let floor = v.floor();
    let diff = v - floor;
    let rounded = if (diff - 0.5).abs() < f64::EPSILON {
        if (floor as i64) % 2 == 0 {
            floor
        } else {
            floor + 1.0
        }
    } else {
        v.round()
    };
    rounded as i64
}

/// Python slice `s[:end]` with negative end support.
fn py_slice_prefix(s: &str, end: i64) -> String {
    let chars: Vec<char> = s.chars().collect();
    let len = chars.len() as i64;
    let real_end = if end < 0 { len + end } else { end };
    let real_end = real_end.clamp(0, len) as usize;
    chars[..real_end].iter().collect()
}

// ============================ MapParser ============================

#[derive(Debug, Clone, Default)]
pub struct WorldInfo {
    pub chapter: i64,
    pub is_repeatable: bool,
    pub is_beyond: bool,
    pub is_legacy: bool,
    pub step_count: i64,
    /// Start of the map's availability window (ms). `<= 0` means "always open".
    pub available_from: i64,
    /// End of the map's availability window (ms). `<= 0` means "never expires".
    pub available_to: i64,
}

/// Whether a map is inside its availability window at `now_ms`.
///
/// Event maps close by setting `available_to` to the event's end timestamp;
/// an expired map must disappear from the world map list and cannot be
/// entered anymore. `available_from <= 0` / `available_to <= 0` mean the
/// corresponding bound is unset (the maps in `database/map` mostly use
/// `-1` / `9999999999999` for permanent maps).
pub fn is_map_available_at(available_from: i64, available_to: i64, now_ms: i64) -> bool {
    let started = available_from <= 0 || now_ms >= available_from;
    let not_ended = available_to <= 0 || now_ms <= available_to;
    started && not_ended
}

#[cfg(test)]
mod availability_tests {
    use super::is_map_available_at;

    #[test]
    fn permanent_maps_stay_available() {
        assert!(is_map_available_at(
            -1,
            9_999_999_999_999,
            1_795_000_000_000
        ));
        assert!(is_map_available_at(
            -1,
            2_106_124_800_000,
            1_795_000_000_000
        ));
        assert!(is_map_available_at(-1, -1, 1_795_000_000_000));
    }

    #[test]
    fn event_maps_expire_at_available_to() {
        // extend4_voyagetofuture: 2026-10-29 .. 2026-11-19 15:00 UTC
        let (from, to) = (1_793_232_000_000, 1_795_100_400_000);
        assert!(is_map_available_at(from, to, from));
        assert!(is_map_available_at(from, to, to));
        assert!(!is_map_available_at(from, to, to + 1));
        assert!(!is_map_available_at(from, to, from - 1));
    }

    #[test]
    fn open_ended_windows() {
        assert!(is_map_available_at(0, 0, 1_795_000_000_000));
        assert!(!is_map_available_at(
            1_795_100_400_001,
            0,
            1_795_000_000_000
        ));
    }

    /// The two newest limited maps, checked against the wiki detail tables.
    #[test]
    fn bundled_event_maps_match_wiki() {
        let mut voyage = super::Map::new("extend4_voyagetofuture".into());
        voyage.from_dict(
            &serde_json::from_str(include_str!(
                "../../database/map/0/extend4_voyagetofuture.json"
            ))
            .unwrap(),
        );
        assert_eq!(voyage.step_count(), 26);
        assert_eq!(voyage.steps.iter().map(|s| s.capture).sum::<i64>(), 750);
        assert_eq!(voyage.available_to, 1_795_100_400_000);
        assert_eq!(voyage.steps[15].items[0].item_type.as_str(), "world_song");
        assert_eq!(voyage.steps[15].items[0].item_id, "voyagetofuture");
        assert_eq!(
            voyage.steps[25].items[0].item_id,
            "core_course_skip_purchase"
        );

        let mut arknights = super::Map::new("arknights_event".into());
        arknights.from_dict(
            &serde_json::from_str(include_str!("../../database/map/0/arknights_event.json"))
                .unwrap(),
        );
        assert_eq!(arknights.step_count(), 14);
        assert_eq!(arknights.steps.iter().map(|s| s.capture).sum::<i64>(), 181);
        assert_eq!(arknights.available_from, 1_794_873_600_000);
        assert_eq!(arknights.available_to, 1_836_918_000_000);
        assert_eq!(arknights.steps[4].items[0].amount, 500);
        assert_eq!(arknights.steps[7].items[0].item_id, "core_generic");
        assert_eq!(arknights.steps[7].items[0].amount, 5);
        assert_eq!(
            arknights.steps[13].items[0].item_type.as_str(),
            "pick_ticket"
        );
    }

    /// The chapter 9/10 maps added from the wiki detail tables.
    #[test]
    fn bundled_chapter_9_10_maps_match_wiki() {
        let mut astral = super::Map::new("astralquantization".into());
        astral.from_dict(
            &serde_json::from_str(include_str!("../../database/map/9/astralquantization.json"))
                .unwrap(),
        );
        assert_eq!(astral.step_count(), 3);
        assert_eq!(astral.steps.iter().map(|s| s.capture).sum::<i64>(), 100);
        assert_eq!(astral.steps[2].items[0].item_type.as_str(), "character");
        assert_eq!(astral.steps[2].items[0].item_id, "30");

        let mut renegade = super::Map::new("renegade".into());
        renegade.from_dict(
            &serde_json::from_str(include_str!("../../database/map/10/renegade.json")).unwrap(),
        );
        assert_eq!(renegade.step_count(), 19);
        assert_eq!(renegade.steps.iter().map(|s| s.capture).sum::<i64>(), 214);
        assert_eq!(renegade.steps[9].plus_stamina_value, Some(2));
        assert_eq!(renegade.steps[18].items[0].item_id, "renegadeark");

        let mut arknights = super::Map::new("arknights".into());
        arknights.from_dict(
            &serde_json::from_str(include_str!("../../database/map/10/arknights.json")).unwrap(),
        );
        assert_eq!(arknights.step_count(), 30);
        assert_eq!(arknights.steps.iter().map(|s| s.capture).sum::<i64>(), 1080);
        assert_eq!(arknights.require_type.as_deref(), Some("pack"));
        assert_eq!(arknights.require_id, serde_json::json!("arknights"));
        let arknights_cores: i64 = arknights
            .steps
            .iter()
            .flat_map(|s| &s.items)
            .filter(|i| i.item_id == "core_arknights")
            .map(|i| i.amount)
            .sum();
        assert_eq!(arknights_cores, 15);

        let mut ds = super::Map::new("diversesystem".into());
        ds.from_dict(
            &serde_json::from_str(include_str!("../../database/map/10/diversesystem.json"))
                .unwrap(),
        );
        assert_eq!(ds.step_count(), 11);
        assert_eq!(ds.steps.iter().map(|s| s.capture).sum::<i64>(), 216);
    }

    #[test]
    fn list_filter_hides_expired_and_future_maps() {
        use std::path::PathBuf;

        let now = 1_795_000_000_000;
        let info = |available_from: i64, available_to: i64| super::WorldInfo {
            chapter: 0,
            available_from,
            available_to,
            ..Default::default()
        };

        let mut data = super::MapParserData {
            map_id_path: ["perm", "expired", "future", "unindexed"]
                .iter()
                .map(|id| (id.to_string(), PathBuf::new()))
                .collect(),
            ..Default::default()
        };
        data.world_info
            .insert("perm".into(), info(-1, 9_999_999_999_999));
        data.world_info.insert("expired".into(), info(-1, now - 1));
        data.world_info
            .insert("future".into(), info(now + 1, 9_999_999_999_999));

        assert_eq!(super::available_ids_at(&data, now), vec!["perm"]);
    }

    /// The parser must index both new event maps (and their availability).
    #[tokio::test]
    async fn parser_indexes_bundled_event_maps() {
        if !std::path::Path::new("database/map").is_dir()
            || !std::path::Path::new("config.toml").is_file()
        {
            return;
        }
        let _ = crate::config::load_config("config.toml");
        super::MapParser::parse().await.unwrap();
        assert_eq!(super::map_parser_step_count("arknights_event"), Some(14));
        assert_eq!(
            super::map_parser_step_count("extend4_voyagetofuture"),
            Some(26)
        );
        assert_eq!(super::map_parser_step_count("astralquantization"), Some(3));
        assert_eq!(super::map_parser_step_count("renegade"), Some(19));
        assert_eq!(super::map_parser_step_count("arknights"), Some(30));
        let info = super::MapParser::get_world_info("arknights_event").unwrap();
        assert_eq!(info["available_from"], 1_794_873_600_000i64);
        assert_eq!(info["available_to"], 1_836_918_000_000i64);
    }
}

#[derive(Default)]
pub struct MapParserData {
    pub map_id_path: Vec<(String, PathBuf)>,
    pub world_info: HashMap<String, WorldInfo>,
    pub world_json: HashMap<String, Value>,
    pub chapter_info: HashMap<i64, Vec<String>>,
    pub chapter_info_without_repeatable: HashMap<i64, Vec<String>>,
    pub world_song_rewards: HashSet<String>,
}

static MAP_PARSER: OnceLock<RwLock<MapParserData>> = OnceLock::new();

fn map_parser() -> &'static RwLock<MapParserData> {
    MAP_PARSER.get_or_init(|| RwLock::new(MapParserData::default()))
}

/// Filter indexed map ids down to those open at `now_ms`.
fn available_ids_at(data: &MapParserData, now_ms: i64) -> Vec<String> {
    data.map_id_path
        .iter()
        .filter(|(id, _)| {
            data.world_info
                .get(id)
                .map(|w| is_map_available_at(w.available_from, w.available_to, now_ms))
                .unwrap_or(false)
        })
        .map(|(id, _)| id.clone())
        .collect()
}

pub struct MapParser;

impl MapParser {
    /// MapParser.parse: walk the world map folder and index all json maps.
    pub async fn parse() -> ArcResult<()> {
        let cfg = config();
        let root = std::path::Path::new(&cfg.world_map_folder_path);
        let mut data = MapParserData::default();

        let mut dirs: Vec<PathBuf> = vec![root.to_path_buf()];
        // os.walk equivalent (breadth-first not needed; order just needs to be stable)
        while let Some(dir) = dirs.pop() {
            let entries = match std::fs::read_dir(&dir) {
                Ok(e) => e,
                Err(_) => continue,
            };
            let mut names: Vec<PathBuf> = Vec::new();
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    dirs.push(path);
                } else {
                    names.push(path);
                }
            }
            names.sort();
            for path in names {
                let file = match path.file_name().and_then(|f| f.to_str()) {
                    Some(f) => f.to_string(),
                    None => continue,
                };
                if !file.ends_with(".json") {
                    continue;
                }
                let map_id = file[..file.len() - 5].to_string();
                let map_data: Value = match std::fs::read_to_string(&path)
                    .ok()
                    .and_then(|text| serde_json::from_str(&text).ok())
                {
                    Some(v) => v,
                    None => continue,
                };
                data.map_id_path.push((map_id.clone(), path));

                let chapter = match map_data.get("chapter").and_then(|v| v.as_i64()) {
                    Some(c) => c,
                    None => continue,
                };
                data.chapter_info
                    .entry(chapter)
                    .or_default()
                    .push(map_id.clone());
                let is_repeatable = map_data
                    .get("is_repeatable")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                if !is_repeatable {
                    data.chapter_info_without_repeatable
                        .entry(chapter)
                        .or_default()
                        .push(map_id.clone());
                }
                let steps = map_data
                    .get("steps")
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default();
                let available_from = map_data
                    .get("available_from")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(-1);
                let available_to = map_data
                    .get("available_to")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(9_999_999_999_999);
                data.world_info.insert(
                    map_id.clone(),
                    WorldInfo {
                        chapter,
                        is_repeatable,
                        is_beyond: map_data
                            .get("is_beyond")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false),
                        is_legacy: map_data
                            .get("is_legacy")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false),
                        step_count: steps.len() as i64,
                        available_from,
                        available_to,
                    },
                );
                for step in &steps {
                    if let Some(items) = step.get("items").and_then(|v| v.as_array()) {
                        for item in items {
                            if item.get("type").and_then(|v| v.as_str()) == Some("world_song") {
                                if let Some(id) = item.get("id").and_then(|v| v.as_str()) {
                                    data.world_song_rewards.insert(id.to_string());
                                }
                            }
                        }
                    }
                }
                data.world_json.insert(map_id, map_data);
            }
        }

        *map_parser().write() = data;
        Ok(())
    }

    /// MapParser.get_world_info(map_id)
    pub fn get_world_info(map_id: &str) -> Option<Value> {
        map_parser().read().world_json.get(map_id).cloned()
    }

    pub fn map_ids() -> Vec<String> {
        map_parser()
            .read()
            .map_id_path
            .iter()
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// Map IDs that are currently inside their availability window.
    ///
    /// Expired (or not-yet-started) event maps are skipped, so they never
    /// reach `/world/map/me`. Permanent maps (`available_from = -1`,
    /// `available_to = 9999999999999`) are always kept.
    pub fn available_map_ids() -> Vec<String> {
        available_ids_at(&map_parser().read(), now_millis())
    }

    /// Whether `map_id` is currently inside its availability window.
    pub fn is_map_available(map_id: &str) -> bool {
        let now = now_millis();
        let data = map_parser().read();
        data.world_info
            .get(map_id)
            .map(|w| is_map_available_at(w.available_from, w.available_to, now))
            .unwrap_or(false)
    }
}

pub fn map_parser_world_song_rewards() -> HashSet<String> {
    map_parser().read().world_song_rewards.clone()
}

/// chapter_id -> map ids (without repeatable maps), cloned.
pub fn map_parser_chapters_without_repeatable() -> HashMap<i64, Vec<String>> {
    map_parser().read().chapter_info_without_repeatable.clone()
}

pub fn map_parser_step_count(map_id: &str) -> Option<i64> {
    map_parser()
        .read()
        .world_info
        .get(map_id)
        .map(|w| w.step_count)
}

// ============================ Step ============================

#[derive(Debug, Clone, Default)]
pub struct Step {
    pub position: i64,
    pub capture: i64,
    pub items: Vec<Item>,
    pub restrict_id: Option<String>,
    pub restrict_ids: Vec<String>,
    pub restrict_type: Option<String>,
    pub restrict_difficulty: Option<i64>,
    pub step_type: Vec<String>,
    pub speed_limit_value: Option<i64>,
    pub plus_stamina_value: Option<i64>,
}

impl Step {
    pub fn to_dict(&self) -> Value {
        let mut r = JsonMap::new();
        r.insert("position".into(), json!(self.position));
        r.insert("capture".into(), json!(self.capture));
        if !self.items.is_empty() {
            r.insert(
                "items".into(),
                json!(self
                    .items
                    .iter()
                    .map(|i| i.to_dict(false, true))
                    .collect::<Vec<_>>()),
            );
        }
        if let Some(rt) = &self.restrict_type {
            if !rt.is_empty() {
                r.insert("restrict_type".into(), json!(rt));
                if let Some(rid) = &self.restrict_id {
                    if !rid.is_empty() {
                        r.insert("restrict_id".into(), json!(rid));
                    }
                }
                if !self.restrict_ids.is_empty() {
                    r.insert("restrict_ids".into(), json!(self.restrict_ids));
                }
            }
        }
        if let Some(rd) = self.restrict_difficulty {
            r.insert("restrict_difficulty".into(), json!(rd));
        }
        if !self.step_type.is_empty() {
            r.insert("step_type".into(), json!(self.step_type));
        }
        if let Some(v) = self.speed_limit_value {
            if v != 0 {
                r.insert("speed_limit_value".into(), json!(v));
            }
        }
        if let Some(v) = self.plus_stamina_value {
            if v != 0 {
                r.insert("plus_stamina_value".into(), json!(v));
            }
        }
        Value::Object(r)
    }

    pub fn from_dict(d: &Value) -> ArcResult<Self> {
        let mut s = Step {
            position: d.get("position").and_then(|v| v.as_i64()).unwrap_or(0),
            capture: d.get("capture").and_then(|v| v.as_i64()).unwrap_or(0),
            restrict_id: d
                .get("restrict_id")
                .and_then(|v| v.as_str())
                .map(str::to_string),
            restrict_ids: d
                .get("restrict_ids")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default(),
            restrict_type: d
                .get("restrict_type")
                .and_then(|v| v.as_str())
                .map(str::to_string),
            restrict_difficulty: d.get("restrict_difficulty").and_then(|v| v.as_i64()),
            step_type: d
                .get("step_type")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default(),
            speed_limit_value: d.get("speed_limit_value").and_then(|v| v.as_i64()),
            plus_stamina_value: d.get("plus_stamina_value").and_then(|v| v.as_i64()),
            items: Vec::new(),
        };
        if let Some(items) = d.get("items").and_then(|v| v.as_array()) {
            for i in items {
                s.items.push(Item::from_dict(i)?);
            }
        }
        Ok(s)
    }
}

// ============================ Map ============================

#[derive(Debug, Clone)]
pub struct Map {
    pub map_id: String,
    pub is_legacy: bool,
    pub is_beyond: bool,
    pub is_breached: bool,
    pub beyond_health: Option<i64>,
    pub character_affinity: Vec<i64>,
    pub affinity_multiplier: Vec<f64>,
    pub chapter: Option<i64>,
    pub available_from: i64,
    pub available_to: i64,
    pub is_repeatable: Option<bool>,
    pub require_id: Value,
    pub require_type: Option<String>,
    pub require_value: i64,
    pub coordinate: Option<String>,
    pub custom_bg: Option<String>,
    pub stamina_cost: Option<i64>,
    pub steps: Vec<Step>,

    pub require_localunlock_songid: Option<String>,
    pub require_localunlock_challengeid: Option<String>,
    pub chain_info: Option<Value>,
    pub requires: Option<Value>,
    pub requires_any: Option<Value>,
    pub disable_over: Option<bool>,
    pub new_law: Option<String>,
    pub is_linkplay_allowed: bool,
    rewards_cache: Option<Vec<Value>>,
}

impl Default for Map {
    fn default() -> Self {
        Self {
            map_id: String::new(),
            is_legacy: false,
            is_beyond: false,
            is_breached: false,
            beyond_health: None,
            character_affinity: vec![],
            affinity_multiplier: vec![],
            chapter: None,
            available_from: -1,
            available_to: 9_999_999_999_999,
            is_repeatable: None,
            require_id: json!(""),
            require_type: Some(String::new()),
            require_value: 1,
            coordinate: None,
            custom_bg: None,
            stamina_cost: None,
            steps: vec![],
            require_localunlock_songid: Some(String::new()),
            require_localunlock_challengeid: Some(String::new()),
            chain_info: None,
            requires: None,
            requires_any: None,
            disable_over: None,
            new_law: None,
            is_linkplay_allowed: false,
            rewards_cache: None,
        }
    }
}

fn is_truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|f| f != 0.0).unwrap_or(true),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

impl Map {
    pub fn new(map_id: String) -> Self {
        Self {
            map_id,
            ..Default::default()
        }
    }

    pub fn step_count(&self) -> i64 {
        self.steps.len() as i64
    }

    pub fn get_rewards(&mut self) -> Vec<Value> {
        if self.rewards_cache.is_none() {
            let mut rewards = Vec::new();
            for step in &self.steps {
                if !step.items.is_empty() {
                    rewards.push(json!({
                        "items": step.items.iter().map(|i| i.to_dict(false, true)).collect::<Vec<_>>(),
                        "position": step.position,
                    }));
                }
            }
            self.rewards_cache = Some(rewards);
        }
        self.rewards_cache.clone().unwrap_or_default()
    }

    pub fn to_dict(&mut self) -> Value {
        if self.chapter.is_none() {
            let _ = self.select_map_info();
        }
        let mut r = JsonMap::new();
        r.insert("map_id".into(), json!(self.map_id));
        r.insert("is_legacy".into(), json!(self.is_legacy));
        r.insert("is_beyond".into(), json!(self.is_beyond));
        r.insert("is_breached".into(), json!(self.is_breached));
        r.insert("beyond_health".into(), json!(self.beyond_health));
        r.insert("character_affinity".into(), json!(self.character_affinity));
        r.insert(
            "affinity_multiplier".into(),
            json!(self.affinity_multiplier),
        );
        r.insert("chapter".into(), json!(self.chapter));
        r.insert("available_from".into(), json!(self.available_from));
        r.insert("available_to".into(), json!(self.available_to));
        r.insert("is_repeatable".into(), json!(self.is_repeatable));
        r.insert("require_id".into(), self.require_id.clone());
        r.insert("require_type".into(), json!(self.require_type));
        r.insert("require_value".into(), json!(self.require_value));
        r.insert("coordinate".into(), json!(self.coordinate));
        r.insert(
            "custom_bg".into(),
            json!(self.custom_bg.as_deref().unwrap_or("")),
        );
        r.insert("stamina_cost".into(), json!(self.stamina_cost));
        r.insert("step_count".into(), json!(self.step_count()));
        r.insert(
            "require_localunlock_songid".into(),
            json!(self.require_localunlock_songid),
        );
        r.insert(
            "require_localunlock_challengeid".into(),
            json!(self.require_localunlock_challengeid),
        );
        r.insert(
            "steps".into(),
            json!(self.steps.iter().map(|s| s.to_dict()).collect::<Vec<_>>()),
        );
        if let Some(c) = &self.chain_info {
            if *c != Value::Null {
                r.insert("chain_info".into(), c.clone());
            }
        }
        if let Some(true) = self.disable_over {
            r.insert("disable_over".into(), json!(true));
        }
        if let Some(nl) = &self.new_law {
            if !nl.is_empty() {
                r.insert("new_law".into(), json!(nl));
            }
        }
        if let Some(v) = &self.requires_any {
            if is_truthy(v) {
                r.insert("requires_any".into(), v.clone());
            }
        }
        if let Some(v) = &self.requires {
            if is_truthy(v) {
                r.insert("requires".into(), v.clone());
            }
        }
        if self.is_linkplay_allowed {
            r.insert("is_linkplay_allowed".into(), json!(true));
        }
        Value::Object(r)
    }

    pub fn from_dict(&mut self, raw: &Value) {
        let b = |k: &str, d: bool| raw.get(k).and_then(|v| v.as_bool()).unwrap_or(d);
        self.is_legacy = b("is_legacy", false);
        self.is_beyond = b("is_beyond", false);
        self.is_breached = b("is_breached", false);
        self.beyond_health = raw.get("beyond_health").and_then(|v| v.as_i64());
        self.character_affinity = raw
            .get("character_affinity")
            .and_then(|v| v.as_array())
            .map(|a| a.iter().filter_map(|x| x.as_i64()).collect())
            .unwrap_or_default();
        self.affinity_multiplier = raw
            .get("affinity_multiplier")
            .and_then(|v| v.as_array())
            .map(|a| a.iter().filter_map(|x| x.as_f64()).collect())
            .unwrap_or_default();
        self.chapter = raw.get("chapter").and_then(|v| v.as_i64());
        self.available_from = raw
            .get("available_from")
            .and_then(|v| v.as_i64())
            .unwrap_or(-1);
        self.available_to = raw
            .get("available_to")
            .and_then(|v| v.as_i64())
            .unwrap_or(9_999_999_999_999);
        self.is_repeatable = raw.get("is_repeatable").and_then(|v| v.as_bool());
        self.require_id = raw.get("require_id").cloned().unwrap_or(json!(""));
        self.require_type = match raw.get("require_type") {
            None => Some(String::new()),
            Some(Value::Null) => None,
            Some(v) => v.as_str().map(str::to_string),
        };
        self.require_value = raw
            .get("require_value")
            .and_then(|v| v.as_i64())
            .unwrap_or(1);
        self.coordinate = raw
            .get("coordinate")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        self.custom_bg = raw
            .get("custom_bg")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        self.stamina_cost = raw.get("stamina_cost").and_then(|v| v.as_i64());
        self.require_localunlock_songid = match raw.get("require_localunlock_songid") {
            None => Some(String::new()),
            Some(Value::Null) => None,
            Some(v) => v.as_str().map(str::to_string),
        };
        self.require_localunlock_challengeid = match raw.get("require_localunlock_challengeid") {
            None => Some(String::new()),
            Some(Value::Null) => None,
            Some(v) => v.as_str().map(str::to_string),
        };
        self.chain_info = raw.get("chain_info").cloned();
        self.is_linkplay_allowed = b("is_linkplay_allowed", false);
        self.disable_over = raw.get("disable_over").and_then(|v| v.as_bool());
        self.new_law = raw
            .get("new_law")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        self.requires_any = raw.get("requires_any").cloned();
        self.requires = raw.get("requires").cloned();

        self.steps = raw
            .get("steps")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|s| Step::from_dict(s).ok())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        self.rewards_cache = None;
    }

    /// Map.select_map_info
    pub fn select_map_info(&mut self) -> ArcResult<()> {
        let info = MapParser::get_world_info(&self.map_id).ok_or_else(|| {
            ArcError::new(format!("World map `{}` is missing.", self.map_id)).status(500)
        })?;
        self.from_dict(&info);
        Ok(())
    }
}

// ============================ UserMap ============================

#[derive(Debug, Clone)]
pub struct UserMap {
    pub map: Map,
    pub user_id: i64,
    pub curr_position: Option<i64>,
    pub curr_capture: f64,
    pub is_locked: Option<bool>,
    pub prev_position: i64,
    pub prev_capture: f64,
}

impl Default for UserMap {
    fn default() -> Self {
        Self::new(String::new(), 0)
    }
}

impl UserMap {
    pub fn new(map_id: String, user_id: i64) -> Self {
        Self {
            map: Map::new(map_id),
            user_id,
            curr_position: None,
            curr_capture: 0.0,
            is_locked: None,
            prev_position: 0,
            prev_capture: 0.0,
        }
    }

    pub fn rewards_for_climbing_to_dict(&self) -> Vec<Value> {
        let mut rewards = Vec::new();
        let start = (self.prev_position + 1).max(0) as usize;
        let end = (self.curr_position.unwrap_or(0) + 1).max(0) as usize;
        if end > self.map.steps.len() {
            return rewards;
        }
        for i in start..end {
            let step = &self.map.steps[i];
            if !step.items.is_empty() {
                rewards.push(json!({
                    "items": step.items.iter().map(|i| i.to_dict(false, true)).collect::<Vec<_>>(),
                    "position": step.position,
                }));
            }
        }
        rewards
    }

    pub fn rewards_for_climbing(&self) -> Vec<Value> {
        self.rewards_for_climbing_to_dict()
    }

    pub fn steps_for_climbing(&self) -> Vec<Step> {
        let start = self.prev_position.max(0) as usize;
        let end = ((self.curr_position.unwrap_or(0)) + 1).max(0) as usize;
        if end > self.map.steps.len() || start > end {
            return Vec::new();
        }
        self.map.steps[start..end].to_vec()
    }

    pub fn to_dict(&mut self, has_map_info: bool, has_steps: bool, has_rewards: bool) -> Value {
        if self.is_locked.is_none() {
            // caller must have selected; fall back lazily handled by routes
        }
        if has_map_info {
            if self.map.chapter.is_none() {
                let _ = self.map.select_map_info();
            }
            let mut r = self.map.to_dict();
            r["curr_position"] = json!(self.curr_position);
            r["curr_capture"] = json!(self.curr_capture);
            r["is_locked"] = json!(self.is_locked.unwrap_or(true));
            r["user_id"] = json!(self.user_id);
            if !has_steps {
                if let Value::Object(ref mut m) = r {
                    m.remove("steps");
                }
            }
            if has_rewards {
                r["rewards"] = json!(self.map.get_rewards());
            }
            r
        } else {
            json!({
                "map_id": self.map.map_id,
                "curr_position": self.curr_position,
                "curr_capture": self.curr_capture,
                "is_locked": self.is_locked.unwrap_or(true),
                "user_id": self.user_id,
            })
        }
    }

    pub async fn initialize(&self, conn: Conn<'_>) -> ArcResult<()> {
        sqlx::query("insert into user_world values(?,?,0,0,1)")
            .bind(self.user_id)
            .bind(&self.map.map_id)
            .execute(&mut **conn)
            .await?;
        Ok(())
    }

    pub async fn update(&self, conn: Conn<'_>) -> ArcResult<()> {
        sqlx::query(
            "update user_world set curr_position=?,curr_capture=?,is_locked=? where user_id=? and map_id=?",
        )
        .bind(self.curr_position.unwrap_or(0))
        .bind(self.curr_capture)
        .bind(if self.is_locked.unwrap_or(true) { 1 } else { 0 })
        .bind(self.user_id)
        .bind(&self.map.map_id)
        .execute(&mut **conn)
        .await?;
        Ok(())
    }

    pub async fn select(&mut self, conn: Conn<'_>) -> ArcResult<()> {
        let row: Option<(Option<i64>, Option<f64>, Option<i64>)> = sqlx::query_as(
            "select curr_position, curr_capture, is_locked from user_world where map_id = ? and user_id = ?",
        )
        .bind(&self.map.map_id)
        .bind(self.user_id)
        .fetch_optional(&mut **conn)
        .await?;
        match row {
            Some((pos, capture, locked)) => {
                self.curr_position = pos;
                self.curr_capture = capture.unwrap_or(0.0);
                self.is_locked = Some(locked.unwrap_or(0) == 1);
            }
            None => {
                self.curr_position = Some(0);
                self.curr_capture = 0.0;
                self.is_locked = Some(true);
                self.initialize(conn).await?;
            }
        }
        Ok(())
    }

    /// UserMap.change_user_current_map
    pub async fn change_user_current_map(&self, conn: Conn<'_>) -> ArcResult<()> {
        sqlx::query("update user set current_map = ? where user_id=?")
            .bind(&self.map.map_id)
            .bind(self.user_id)
            .execute(&mut **conn)
            .await?;
        Ok(())
    }

    /// UserMap.unlock -> bool (true when unlocked)
    pub async fn unlock(&mut self, conn: Conn<'_>) -> ArcResult<bool> {
        self.select(conn).await?;
        if self.is_locked.unwrap_or(true) {
            self.is_locked = Some(false);
            self.curr_position = Some(0);
            self.curr_capture = 0.0;
            self.map.select_map_info()?;
            if let Some(require_type) = self.map.require_type.clone() {
                if require_type == "pack" || require_type == "single" {
                    let item_id = self
                        .map
                        .require_id
                        .as_str()
                        .map(str::to_string)
                        .unwrap_or_default();
                    let row: Option<(Option<i64>,)> = sqlx::query_as(
                        "select amount from user_item where user_id=? and item_id=? and type=?",
                    )
                    .bind(self.user_id)
                    .bind(&item_id)
                    .bind(&require_type)
                    .fetch_optional(&mut **conn)
                    .await?;
                    let amount = row.and_then(|r| r.0).unwrap_or(0);
                    if amount == 0 {
                        self.is_locked = Some(true);
                    }
                }
            }
            self.update(conn).await?;
        }
        Ok(!self.is_locked.unwrap_or(true))
    }

    /// UserMap.climb
    pub fn climb(&mut self, step_value: f64) -> ArcResult<()> {
        if step_value < 0.0 {
            return Err(ArcError::input("`Step_value` must be non-negative."));
        }
        if self.curr_position.is_none() {
            // Python selects here (DB) — caller must ensure select() was called.
            self.curr_position = Some(0);
        }
        if self.map.chapter.is_none() {
            self.map.select_map_info()?;
        }
        if self.is_locked.unwrap_or(true) {
            return Err(ArcError::map_locked("The map is locked."));
        }

        self.prev_capture = self.curr_capture;
        self.prev_position = self.curr_position.unwrap_or(0);

        let step_count = self.map.step_count();
        if step_count == 0 {
            self.curr_position = Some(0);
            self.curr_capture = 0.0;
            return Ok(());
        }

        if self.map.is_beyond {
            let health = self.map.beyond_health.unwrap_or(0) as f64;
            let dt = health - self.prev_capture;
            self.curr_capture = if dt >= step_value {
                self.prev_capture + step_value
            } else {
                health
            };

            let mut i: i64 = 0;
            let mut t = self.prev_capture + step_value;
            while i < step_count && t > 0.0 {
                let dt = self.map.steps[i as usize].capture as f64;
                if dt > t {
                    t = 0.0;
                } else {
                    t -= dt;
                    i += 1;
                }
            }
            self.curr_position = Some(if i >= step_count { step_count - 1 } else { i });
        } else {
            let mut i = self.prev_position;
            let mut j = self.prev_capture;
            let mut t = step_value;
            while t > 0.0 && i < step_count {
                let dt = self.map.steps[i as usize].capture as f64 - j;
                if dt > t {
                    j += t;
                    t = 0.0;
                } else {
                    t -= dt;
                    j = 0.0;
                    i += 1;
                }
            }
            if i >= step_count {
                self.curr_position = Some(step_count - 1);
                self.curr_capture = 0.0;
            } else {
                self.curr_position = Some(i);
                self.curr_capture = j;
            }
        }
        Ok(())
    }

    pub fn reclimb(&mut self, step_value: f64) -> ArcResult<()> {
        self.curr_position = Some(self.prev_position);
        self.curr_capture = self.prev_capture;
        self.climb(step_value)
    }
}

// ============================ WorldPlay ============================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorldKind {
    World,
    Beyond,
    Breached,
}

#[derive(Debug, Clone)]
pub struct WorldPlay {
    pub kind: WorldKind,
    pub character_used: CharacterCore,
    pub character_bonus_progress_normalized: Option<f64>,
    pub prog_tempest: Option<f64>,
    pub prog_skill_increase: Option<f64>,
    pub over_skill_increase: Option<f64>,
    pub kanae_added_progress: Option<f64>,
    pub kanae_stored_progress: Option<f64>,
    pub new_law_prog: Option<f64>,
    pub full_unlock_character: bool,
}

impl WorldPlay {
    pub fn new(kind: WorldKind) -> Self {
        Self {
            kind,
            character_used: CharacterCore::new(0),
            character_bonus_progress_normalized: None,
            prog_tempest: None,
            prog_skill_increase: None,
            over_skill_increase: None,
            kanae_added_progress: None,
            kanae_stored_progress: None,
            new_law_prog: None,
            full_unlock_character: false,
        }
    }

    fn over_value(&self) -> f64 {
        self.character_used.overdrive_value() + self.over_skill_increase.unwrap_or(0.0)
    }

    fn prog_value(&self) -> f64 {
        self.character_used.prog_value() + self.prog_skill_increase.unwrap_or(0.0)
    }

    fn character_bonus_progress(&self, step_times: f64) -> f64 {
        self.character_bonus_progress_normalized.unwrap_or(0.0) * step_times
    }

    pub fn step_times(&self, up: &super::score::UserPlay) -> f64 {
        match self.kind {
            WorldKind::World => {
                up.stamina_multiply as f64 * up.fragment_multiply as f64 / 100.0
                    * (up.prog_boost_multiply as f64 / 100.0 + 1.0)
            }
            WorldKind::Beyond => {
                up.stamina_multiply as f64 * up.fragment_multiply as f64 / 100.0
                    * (1.0
                        + up.prog_boost_multiply as f64 / 100.0
                        + up.beyond_boost_gauge_usage as f64 / 100.0)
            }
            WorldKind::Breached => {
                up.stamina_multiply as f64 * up.fragment_multiply as f64 / 100.0
                    * (1.0
                        + up.prog_boost_multiply as f64 / 100.0
                        + up.beyond_boost_gauge_usage as f64 / 100.0)
            }
        }
    }

    pub fn exp_times(&self, up: &super::score::UserPlay) -> f64 {
        up.stamina_multiply as f64 * (up.prog_boost_multiply as f64 / 100.0 + 1.0)
    }

    pub fn base_progress(&self, up: &super::score::UserPlay) -> f64 {
        match self.kind {
            WorldKind::World => 2.5 + 2.45 * up.score.rating.max(0.0).sqrt(),
            WorldKind::Beyond | WorldKind::Breached => {
                up.score.rating.max(0.0).sqrt() * 0.43
                    + if up.score.clear_type == Some(0) {
                        25.0 / 28.0
                    } else {
                        75.0 / 28.0
                    }
            }
        }
    }

    pub fn affinity_multiplier(&self, map: &Map) -> f64 {
        if self.kind != WorldKind::Beyond && self.kind != WorldKind::Breached {
            return 1.0;
        }
        if self.kind == WorldKind::Breached {
            return 1.0;
        }
        if let Some(pos) = map
            .character_affinity
            .iter()
            .position(|id| *id == self.character_used.character_id)
        {
            map.affinity_multiplier.get(pos).copied().unwrap_or(1.0)
        } else {
            1.0
        }
    }

    pub fn partner_multiply(&self, map: &Map) -> f64 {
        match self.kind {
            WorldKind::World => self.partner_adjusted_prog() / 50.0,
            WorldKind::Beyond => {
                let mut overdrive = self.character_used.overdrive_value();
                if let Some(v) = self.over_skill_increase {
                    overdrive += v;
                }
                overdrive / 50.0
            }
            WorldKind::Breached => self.new_law_multiply(map),
        }
    }

    fn partner_adjusted_prog(&self) -> f64 {
        let mut prog = self.character_used.prog_value();
        if let Some(t) = self.prog_tempest {
            prog += t;
        }
        if let Some(v) = self.prog_skill_increase {
            prog += v;
        }
        prog
    }

    pub fn progress_normalized(&self, map: &Map, up: &super::score::UserPlay) -> f64 {
        match self.kind {
            WorldKind::World => self.base_progress(up) * self.partner_multiply(map),
            WorldKind::Beyond => {
                self.base_progress(up) * self.partner_multiply(map) * self.affinity_multiplier(map)
            }
            WorldKind::Breached => {
                if map.disable_over.unwrap_or(false) {
                    self.base_progress(up) * self.new_law_multiply(map)
                } else {
                    self.base_progress(up) * (self.over_value() / 50.0) * self.new_law_multiply(map)
                }
            }
        }
    }

    pub fn new_law_multiply(&self, _map: &Map) -> f64 {
        match self.new_law_prog {
            None => 1.0,
            Some(v) => v / 50.0,
        }
    }

    pub fn progress_before_linkplay_boost(&self, map: &Map, up: &super::score::UserPlay) -> f64 {
        match self.kind {
            WorldKind::World => {
                self.progress_normalized(map, up)
                    + self.character_bonus_progress_normalized.unwrap_or(0.0)
            }
            _ => self.progress_normalized(map, up),
        }
    }

    pub fn linkplay_boost(&self, map: &Map, up: &super::score::UserPlay) -> f64 {
        if !map.is_linkplay_allowed {
            return 1.0;
        }
        let score = up.room_total_score.unwrap_or(0);
        let player_count = up.room_total_players.unwrap_or(0);
        if score != 0 && player_count != 0 {
            let factor = if player_count >= 4 {
                80_000_000.0
            } else if player_count == 3 {
                100_000_000.0
            } else if player_count == 2 {
                200_000_000.0
            } else {
                return 1.0;
            };
            1.0 + score as f64 / factor
        } else {
            1.0
        }
    }

    pub fn final_progress(&self, map: &Map, up: &super::score::UserPlay) -> f64 {
        match self.kind {
            WorldKind::World => {
                self.progress_before_linkplay_boost(map, up)
                    * self.linkplay_boost(map, up)
                    * self.step_times(up)
                    + self.kanae_added_progress.unwrap_or(0.0)
                    - self.kanae_stored_progress.unwrap_or(0.0)
            }
            _ => self.progress_normalized(map, up) * self.step_times(up),
        }
    }

    /// called at start of WorldPlay.update; prepares character_used
    pub async fn before_update(
        &mut self,
        conn: Conn<'_>,
        user: &mut UserInfo,
        up: &mut super::score::UserPlay,
    ) -> ArcResult<()> {
        if up.prog_boost_multiply != 0 {
            user.update_user_column(conn, "prog_boost", json!(0))
                .await?;
        }
        up.clear_play_state(conn, user.user_id).await?;

        user.select_user_about_character(conn).await?;
        let chars = user.characters_list(conn).await?;
        user.ensure_character_owned(conn, &chars).await?;
        let full = user_full_unlock(conn, user.user_id, FullUnlockFeature::Character).await;
        self.full_unlock_character = full;
        user.character
            .select_character_info(conn, user.user_id, full)
            .await?;

        if !user.is_skill_sealed {
            self.character_used = user.character.clone();
            if up.beyond_gauge == 0 && user.kanae_stored_prog > 0.0 {
                self.kanae_added_progress = Some(user.kanae_stored_prog);
            }
            if up.invasion_flag == Some(1)
                || (up.invasion_flag == Some(2) && up.score.health.unwrap_or(0) <= 0)
            {
                let mut ch = CharacterCore::new(72);
                ch.select_character_info(conn, user.user_id, full).await?;
                self.character_used = ch;
            }
        } else {
            self.character_used = CharacterCore::new(user.character.character_id);
            self.character_used.level = user.character.level;
            self.character_used.exp = user.character.exp;
            self.character_used.frag = [50.0, 50.0, 50.0];
            self.character_used.prog = [50.0, 50.0, 50.0];
            self.character_used.overdrive = [50.0, 50.0, 50.0];
        }
        Ok(())
    }

    /// before_calculate: special tempest + skill factories
    pub async fn before_calculate(
        &mut self,
        conn: Conn<'_>,
        user: &mut UserInfo,
        up: &mut super::score::UserPlay,
    ) -> ArcResult<()> {
        let skill = self.character_used.skill_id_displayed();

        if up.beyond_gauge == 0 && self.character_used.character_id == 35 && skill.is_some() {
            self.special_tempest(conn, user).await?;
        }

        let Some(skill) = skill else { return Ok(()) };
        match skill.as_str() {
            "skill_vita" => self.skill_vita(up),
            "skill_mika" => self.skill_mika(up),
            "skill_ilith_ivy" => self.skill_ilith_ivy(up),
            "ilith_awakened_skill" => self.ilith_awakened_skill(up),
            "skill_hikari_vanessa" => self.skill_hikari_vanessa(up),
            "skill_mithra" => self.skill_mithra(up),
            "skill_chinatsu" => self.skill_chinatsu(up),
            "skill_salt" => self.skill_salt(conn, user).await?,
            "skill_hikari_selene" => self.skill_hikari_selene(up),
            "skill_nami_sui" => self.skill_nami_sui(up),
            "skill_vita_arc" => self.skill_vita_arc(up),
            "skill_maya_uncap" => self.skill_maya_uncap(up),
            "skill_hikari_tairitsu_debut" => self.skill_hikari_tairitsu_debut(up),
            _ => {}
        }
        Ok(())
    }

    /// after_climb: skill factory (post-climb)
    pub async fn after_climb(
        &mut self,
        conn: Conn<'_>,
        user: &mut UserInfo,
        up: &mut super::score::UserPlay,
    ) -> ArcResult<()> {
        let Some(skill) = self.character_used.skill_id_displayed() else {
            return Ok(());
        };
        match skill.as_str() {
            "eto_uncap" => self.eto_uncap(user, up)?,
            "ayu_uncap" => self.ayu_uncap(user, up)?,
            "skill_fatalis" => self.skill_fatalis(conn, user).await?,
            "skill_amane" => self.skill_amane(user, up)?,
            "skill_maya" => self.skill_maya(conn, user, up).await?,
            "luna_uncap" => self.luna_uncap(user, up)?,
            "skill_kanae_uncap" => self.skill_kanae_uncap(user, up)?,
            "skill_eto_hoppe" => self.skill_eto_hoppe(user, up)?,
            "skill_intruder" => self.skill_intruder(user, up)?,
            "skill_nonoka_uncap" => self.skill_nonoka_uncap(user, up)?,
            _ => {}
        }
        Ok(())
    }

    /// breached world law (only Breached kind)
    pub async fn breached_before_calculate(&mut self, user: &mut UserInfo) {
        let Some(law) = user.current_map.map.new_law.clone() else {
            return;
        };
        match law.as_str() {
            "over100_step50" => {
                self.new_law_prog = Some(self.over_value() + self.prog_value() / 2.0)
            }
            "frag50" => self.new_law_prog = Some(self.character_used.frag_value()),
            "lowlevel" => {
                self.new_law_prog =
                    Some(50.0 * (2.0 - 0.1 * self.character_used.level as f64).max(1.0))
            }
            "antiheroism" => {
                let over = self.over_value();
                let prog = self.prog_value();
                let x = (over - self.character_used.frag_value()).abs();
                let y = (over - prog).abs();
                self.new_law_prog = Some(over - (x - y).abs());
            }
            _ => {}
        }
    }

    /// after_update: rewards / stamina step / character exp / map persist
    pub async fn after_update(
        &mut self,
        conn: Conn<'_>,
        user: &mut UserInfo,
        up: &mut super::score::UserPlay,
    ) -> ArcResult<()> {
        // item rewards
        for reward in user.current_map.rewards_for_climbing() {
            if let Some(items) = reward.get("items").and_then(|v| v.as_array()) {
                for i in items {
                    let item = Item::from_dict(i)?;
                    item.user_claim(conn, user.user_id).await?;
                }
            }
        }

        // plusstamina step
        if let Some(last) = user.current_map.steps_for_climbing().last() {
            if last.step_type.iter().any(|t| t == "plusstamina") {
                if let Some(v) = last.plus_stamina_value {
                    let before = user.stamina.stamina();
                    user.stamina.set_stamina_value((before + v) as f64);
                    sqlx::query("update user set max_stamina_ts=?, stamina=? where user_id=?")
                        .bind(user.stamina.max_stamina_ts)
                        .bind(user.stamina.stamina())
                        .bind(user.user_id)
                        .execute(&mut **conn)
                        .await?;
                }
            }
        }

        // character upgrade (only for a real user_char roster entry; sealed
        // skills and full-unlock use a virtual character with no exp path)
        if !user.is_skill_sealed && !self.full_unlock_character {
            let exp = self.exp_times(up) * up.score.rating * 6.0;
            self.character_used
                .upgrade(conn, user.user_id, self.full_unlock_character, exp)
                .await?;
        }

        // repeatable map wrap
        let step_count = user.current_map.map.step_count();
        if user.current_map.curr_position == Some(step_count - 1)
            && user.current_map.map.is_repeatable.unwrap_or(false)
        {
            user.current_map.curr_position = Some(0);
        }

        user.current_map.update(conn).await?;
        user.update_user_world_complete_info(conn).await?;
        Ok(())
    }

    /// World/beyond/breached extra after_update
    pub async fn kind_after_update(
        &mut self,
        conn: Conn<'_>,
        user: &mut UserInfo,
        up: &mut super::score::UserPlay,
    ) -> ArcResult<()> {
        match self.kind {
            WorldKind::World => {
                user.beyond_boost_gauge += self.beyond_boost_gauge_addition(up);
                user.beyond_boost_gauge = user.beyond_boost_gauge.min(200.0);
                user.update_user_column(conn, "beyond_boost_gauge", json!(user.beyond_boost_gauge))
                    .await?;

                if let Some(stored) = self.kanae_stored_progress {
                    user.kanae_stored_prog = stored;
                    user.update_user_column(conn, "kanae_stored_prog", json!(stored))
                        .await?;
                    return Ok(());
                }
                if self.kanae_added_progress.is_none() {
                    return Ok(());
                }
                self.kanae_stored_progress = Some(0.0);
                user.kanae_stored_prog = 0.0;
                user.update_user_column(conn, "kanae_stored_prog", json!(0))
                    .await?;
                Ok(())
            }
            WorldKind::Beyond => {
                if up.beyond_boost_gauge_usage != 0
                    && up.beyond_boost_gauge_usage as f64 <= user.beyond_boost_gauge
                {
                    user.beyond_boost_gauge -= up.beyond_boost_gauge_usage as f64;
                    if user.beyond_boost_gauge.abs() <= 1e-5 {
                        user.beyond_boost_gauge = 0.0;
                    }
                    user.update_user_column(
                        conn,
                        "beyond_boost_gauge",
                        json!(user.beyond_boost_gauge),
                    )
                    .await?;
                }
                Ok(())
            }
            WorldKind::Breached => {
                if up.beyond_boost_gauge_usage != 0
                    && up.beyond_boost_gauge_usage as f64 <= user.beyond_boost_gauge
                {
                    user.beyond_boost_gauge -= up.beyond_boost_gauge_usage as f64;
                    if user.beyond_boost_gauge.abs() <= 1e-5 {
                        user.beyond_boost_gauge = 0.0;
                    }
                    user.update_user_column(
                        conn,
                        "beyond_boost_gauge",
                        json!(user.beyond_boost_gauge),
                    )
                    .await?;
                }
                Ok(())
            }
        }
    }

    pub fn beyond_boost_gauge_addition(&self, up: &super::score::UserPlay) -> f64 {
        2.45 * up.score.rating.max(0.0).sqrt() + 27.0
    }

    /// WorldPlay.update (full pipeline)
    pub async fn update(
        &mut self,
        conn: Conn<'_>,
        user: &mut UserInfo,
        up: &mut super::score::UserPlay,
    ) -> ArcResult<()> {
        self.before_update(conn, user, up).await?;
        self.before_calculate(conn, user, up).await?;
        if self.kind == WorldKind::Breached {
            self.breached_before_calculate(user).await;
        }
        if user.current_map.curr_position.is_none() {
            user.current_map.select(conn).await?;
        }
        let map = user.current_map.map.clone();
        let final_progress = self.final_progress(&map, up);
        user.current_map.climb(final_progress)?;
        self.after_climb(conn, user, up).await?;
        self.after_update(conn, user, up).await?;
        self.kind_after_update(conn, user, up).await?;
        Ok(())
    }

    // -------------------- skills --------------------

    async fn special_tempest(&mut self, conn: Conn<'_>, user: &UserInfo) -> ArcResult<()> {
        if self.full_unlock_character {
            self.prog_tempest = Some(60.0);
            return Ok(());
        }
        // SUM() over the INT `level` column yields DECIMAL; cast it to a
        // signed integer so it decodes into i64.
        let row: Option<(Option<i64>,)> =
            sqlx::query_as("select cast(sum(level) as signed) from user_char where user_id=?")
                .bind(user.user_id)
                .fetch_optional(&mut **conn)
                .await?;
        let v = (row.and_then(|r| r.0).unwrap_or(0) as f64 / 10.0).clamp(0.0, 60.0);
        self.prog_tempest = Some(v);
        Ok(())
    }

    fn skill_vita(&mut self, up: &super::score::UserPlay) {
        self.over_skill_increase = Some(0.0);
        let health = up.score.health.unwrap_or(0);
        if 0 < health && health <= 100 {
            self.over_skill_increase = Some(health as f64 / 10.0);
        }
    }

    fn has_fragment_reward(user: &UserInfo) -> bool {
        // Only the steps covered by this climb count (UserMap.rewards_for_climbing),
        // not every reward present anywhere in the map.
        for reward in user.current_map.rewards_for_climbing() {
            if let Some(items) = reward.get("items").and_then(|v| v.as_array()) {
                for item in items {
                    if item.get("type").and_then(|v| v.as_str()) == Some("fragment") {
                        return true;
                    }
                }
            }
        }
        false
    }

    fn eto_uncap(&mut self, user: &mut UserInfo, up: &super::score::UserPlay) -> ArcResult<()> {
        let map = user.current_map.map.clone();
        if Self::has_fragment_reward(user) {
            self.character_bonus_progress_normalized = Some(ETO_UNCAP_BONUS_PROGRESS as f64);
        }
        let fp = self.final_progress(&map, up);
        user.current_map.reclimb(fp)
    }

    fn luna_uncap(&mut self, user: &mut UserInfo, up: &super::score::UserPlay) -> ArcResult<()> {
        let map = user.current_map.map.clone();
        if let Some(first) = user.current_map.steps_for_climbing().first() {
            if first.restrict_id.is_some() && first.restrict_type.is_some() {
                self.character_bonus_progress_normalized = Some(LUNA_UNCAP_BONUS_PROGRESS as f64);
                let fp = self.final_progress(&map, up);
                user.current_map.reclimb(fp)?;
            }
        }
        Ok(())
    }

    fn ayu_uncap(&mut self, user: &mut UserInfo, up: &super::score::UserPlay) -> ArcResult<()> {
        let map = user.current_map.map.clone();
        let bonus = rand_range(-AYU_UNCAP_BONUS_PROGRESS, AYU_UNCAP_BONUS_PROGRESS) as f64;
        self.character_bonus_progress_normalized = Some(bonus);
        let norm = self.progress_normalized(&map, up);
        if norm + self.character_bonus_progress_normalized.unwrap_or(0.0) < 0.0 {
            self.character_bonus_progress_normalized = Some(-norm);
        }
        let fp = self.final_progress(&map, up);
        user.current_map.reclimb(fp)
    }

    async fn skill_fatalis(&mut self, conn: Conn<'_>, user: &mut UserInfo) -> ArcResult<()> {
        user.world_mode_locked_end_ts = now_millis() + SKILL_FATALIS_WORLD_LOCKED_TIME;
        user.update_user_column(
            conn,
            "world_mode_locked_end_ts",
            json!(user.world_mode_locked_end_ts),
        )
        .await
    }

    fn skill_amane(&mut self, user: &mut UserInfo, up: &super::score::UserPlay) -> ArcResult<()> {
        let map = user.current_map.map.clone();
        let first_types = user
            .current_map
            .steps_for_climbing()
            .first()
            .map(|s| s.step_type.clone())
            .unwrap_or_default();
        if (first_types.iter().any(|t| t == "randomsong")
            || first_types.iter().any(|t| t == "speedlimit"))
            && up.score.song_grade() < 5
        {
            let norm = self.progress_normalized(&map, up);
            self.character_bonus_progress_normalized = Some(-norm / 2.0);
            let fp = self.final_progress(&map, up);
            user.current_map.reclimb(fp)?;
        }
        Ok(())
    }

    fn ilith_awakened_skill(&mut self, up: &super::score::UserPlay) {
        if up.score.health.unwrap_or(0) > 0 {
            self.prog_skill_increase = Some(6.0);
        }
    }

    fn skill_mika(&mut self, up: &super::score::UserPlay) {
        if up
            .score
            .song
            .song_id
            .as_deref()
            .map(|s| SKILL_MIKA_SONGS.contains(&s))
            .unwrap_or(false)
            && up.score.clear_type != Some(0)
        {
            self.over_skill_increase = Some(self.character_used.overdrive_value());
            self.prog_skill_increase = Some(self.character_used.prog_value());
        }
    }

    fn skill_mithra(&mut self, up: &super::score::UserPlay) {
        if let Some(v) = up.combo_interval_bonus {
            if v != 0 {
                self.character_bonus_progress_normalized = Some(v as f64);
            }
        }
    }

    fn skill_ilith_ivy(&mut self, up: &super::score::UserPlay) {
        let Some(flag) = &up.skill_cytusii_flag else {
            return;
        };
        let end = up.highest_health.unwrap_or(0) / 20;
        let x = py_slice_prefix(flag, end);
        self.over_skill_increase = Some(x.matches('2').count() as f64 * 10.0);
        self.prog_skill_increase = Some(x.matches('1').count() as f64 * 10.0);
    }

    fn skill_hikari_vanessa(&mut self, up: &super::score::UserPlay) {
        let Some(flag) = &up.skill_cytusii_flag else {
            return;
        };
        let end = 5 - up.lowest_health.unwrap_or(0) / 20;
        let x = py_slice_prefix(flag, end);
        self.over_skill_increase = Some(-(x.matches('2').count() as f64) * 10.0);
        self.prog_skill_increase = Some(-(x.matches('1').count() as f64) * 10.0);
    }

    async fn skill_maya(
        &mut self,
        conn: Conn<'_>,
        user: &mut UserInfo,
        up: &super::score::UserPlay,
    ) -> ArcResult<()> {
        let map = user.current_map.map.clone();
        if self.character_used.skill_flag {
            let norm = self.progress_normalized(&map, up);
            self.character_bonus_progress_normalized = Some(norm);
            let fp = self.final_progress(&map, up);
            user.current_map.reclimb(fp)?;
        }
        self.character_used
            .change_skill_state(conn, user.user_id, self.full_unlock_character)
            .await
    }

    fn skill_kanae_uncap(
        &mut self,
        user: &mut UserInfo,
        up: &super::score::UserPlay,
    ) -> ArcResult<()> {
        let map = user.current_map.map.clone();
        if map.stamina_cost.unwrap_or(0) > 0 {
            let norm = self.progress_normalized(&map, up);
            self.kanae_stored_progress = Some(norm);
            let fp = self.final_progress(&map, up);
            user.current_map.reclimb(fp)?;
        }
        Ok(())
    }

    fn skill_eto_hoppe(
        &mut self,
        user: &mut UserInfo,
        up: &super::score::UserPlay,
    ) -> ArcResult<()> {
        let map = user.current_map.map.clone();
        if user.stamina.stamina() >= 6 {
            let norm = self.progress_normalized(&map, up);
            self.character_bonus_progress_normalized = Some(norm);
            let fp = self.final_progress(&map, up);
            user.current_map.reclimb(fp)?;
        }
        Ok(())
    }

    fn skill_chinatsu(&mut self, up: &super::score::UserPlay) {
        let Some(flag) = &up.skill_chinatsu_flag else {
            return;
        };
        let Some(hp_bonus) = up.hp_interval_bonus else {
            return;
        };
        let end = (flag.chars().count() as i64).min(hp_bonus);
        let x = py_slice_prefix(flag, end);
        self.over_skill_increase = Some(x.matches('2').count() as f64 * 5.0);
        self.prog_skill_increase = Some(x.matches('1').count() as f64 * 5.0);
    }

    fn skill_intruder(
        &mut self,
        user: &mut UserInfo,
        up: &super::score::UserPlay,
    ) -> ArcResult<()> {
        let map = user.current_map.map.clone();
        if up.invasion_flag.unwrap_or(0) != 0 {
            let norm = self.progress_normalized(&map, up);
            self.character_bonus_progress_normalized = Some(norm);
            let fp = self.final_progress(&map, up);
            user.current_map.reclimb(fp)?;
        }
        Ok(())
    }

    async fn skill_salt(&mut self, conn: Conn<'_>, user: &UserInfo) -> ArcResult<()> {
        if self.full_unlock_character {
            self.character_bonus_progress_normalized = Some(10.0);
            return Ok(());
        }
        let chapter_id = user.current_map.map.chapter.unwrap_or(0);
        let mut kvd = UserKVTable::new(conn, user.user_id, "world");
        let count: i64 = kvd
            .get("chapter_complete_count", chapter_id)
            .await?
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        let chapters = map_parser_chapters_without_repeatable();
        let total = chapters.get(&chapter_id).map(|v| v.len()).unwrap_or(0) as i64;
        let count = if total > 0 { count.min(total) } else { count };
        let radio = if total > 0 {
            count as f64 / total as f64
        } else {
            1.0
        };
        self.character_bonus_progress_normalized = Some(10.0 * radio);
        Ok(())
    }

    fn skill_hikari_selene(&mut self, up: &super::score::UserPlay) {
        self.over_skill_increase = Some(0.0);
        self.prog_skill_increase = Some(0.0);
        let health = up.score.health.unwrap_or(0);
        if 0 < health && health <= 100 {
            let v = (health / 10) as f64 * 2.0;
            self.over_skill_increase = Some(v);
            self.prog_skill_increase = Some(v);
        }
    }

    fn skill_nami_sui(&mut self, up: &super::score::UserPlay) {
        let Some(fever) = up.fever_bonus else {
            return;
        };
        self.character_bonus_progress_normalized = Some(fever as f64 / 1000.0);
    }

    fn skill_nonoka_uncap(
        &mut self,
        user: &mut UserInfo,
        up: &super::score::UserPlay,
    ) -> ArcResult<()> {
        let map = user.current_map.map.clone();
        let Some(rank_bonus) = up.rank_bonus else {
            return Ok(());
        };
        let norm = self.progress_normalized(&map, up);
        self.character_bonus_progress_normalized = Some(rank_bonus as f64 * 0.1 * norm);
        let fp = self.final_progress(&map, up);
        user.current_map.reclimb(fp)
    }

    fn skill_vita_arc(&mut self, up: &super::score::UserPlay) {
        let x = up.score.near_count.unwrap_or(0) / 2;
        let over = self.character_used.overdrive_value();
        self.over_skill_increase = Some(-(x as f64).min(over));
    }

    fn skill_maya_uncap(&mut self, up: &super::score::UserPlay) {
        let Some(gauge) = up.maya_gauge else {
            return;
        };
        if gauge >= 0 {
            self.over_skill_increase = Some(gauge as f64);
            self.prog_skill_increase = Some(gauge as f64);
        }
    }

    fn skill_hikari_tairitsu_debut(&mut self, up: &super::score::UserPlay) {
        let Some(bonus) = up.nextstage_bonus else {
            return;
        };
        if bonus > 0 {
            self.over_skill_increase = Some(20.0);
            self.prog_skill_increase = Some(20.0);
        }
    }

    /// WorldPlay.to_dict (game response for score upload)
    pub fn to_dict(&self, user: &UserInfo, up: &super::score::UserPlay) -> Value {
        let map = &user.current_map.map;
        let arcmap = &user.current_map;
        let mut r = JsonMap::new();
        r.insert(
            "rewards".into(),
            json!(arcmap.rewards_for_climbing_to_dict()),
        );
        r.insert("exp".into(), json!(self.character_used.exp));
        r.insert("level".into(), json!(self.character_used.level));
        r.insert("base_progress".into(), json!(self.base_progress(up)));
        r.insert("progress".into(), json!(self.final_progress(map, up)));
        r.insert(
            "user_map".into(),
            json!({
                "user_id": user.user_id,
                "curr_position": arcmap.curr_position,
                "curr_capture": arcmap.curr_capture,
                "is_locked": arcmap.is_locked.unwrap_or(true),
                "map_id": map.map_id,
                "prev_capture": arcmap.prev_capture,
                "prev_position": arcmap.prev_position,
                "beyond_health": map.beyond_health,
            }),
        );
        let mut char_stats = json!({
            "character_id": self.character_used.character_id,
            "frag": self.character_used.frag_value(),
            "prog": self.character_used.prog_value(),
            "overdrive": self.character_used.overdrive_value(),
        });
        r.insert("char_stats".into(), char_stats.clone());
        r.insert("current_stamina".into(), json!(user.stamina.stamina()));
        r.insert("max_stamina_ts".into(), json!(user.stamina.max_stamina_ts));
        r.insert(
            "world_mode_locked_end_ts".into(),
            json!(user.world_mode_locked_end_ts),
        );
        r.insert("beyond_boost_gauge".into(), json!(user.beyond_boost_gauge));
        r.insert(
            "progress_before_sub_boost".into(),
            json!(self.final_progress(map, up)),
        );
        r.insert("progress_sub_boost_amount".into(), json!(0));
        r.insert("partner_multiply".into(), json!(self.partner_multiply(map)));

        if self.character_used.skill_id_displayed().as_deref() == Some("skill_maya") {
            char_stats["skill_state"] = json!(if self.character_used.skill_flag {
                "add_random"
            } else {
                "remove_random"
            });
            r.insert("char_stats".into(), char_stats.clone());
        }

        if up.stamina_multiply != 1 {
            r.insert("stamina_multiply".into(), json!(up.stamina_multiply));
        }
        if up.fragment_multiply != 100 {
            r.insert("fragment_multiply".into(), json!(up.fragment_multiply));
        }
        if up.prog_boost_multiply != 0 {
            r.insert("prog_boost_multiply".into(), json!(up.prog_boost_multiply));
        }

        if map.is_linkplay_allowed {
            r.insert("linkplay_boost".into(), json!(self.linkplay_boost(map, up)));
            r.insert(
                "progress_before_linkplay_boost".into(),
                json!(self.progress_before_linkplay_boost(map, up)),
            );
            r.insert(
                "progress_linkplay_boost_amount".into(),
                json!(
                    self.progress_before_linkplay_boost(map, up)
                        * (self.linkplay_boost(map, up) - 1.0)
                        * self.step_times(up)
                ),
            );
        }

        // kind-specific fields
        match self.kind {
            WorldKind::World => {
                r.insert(
                    "progress_partial_after_stat".into(),
                    json!(self.progress_normalized(map, up)),
                );
                if let Some(v) = self.character_bonus_progress_normalized {
                    r.insert("character_bonus_progress".into(), json!(v));
                    r.insert("character_bonus_progress_normalized".into(), json!(v));
                }
                if let Some(v) = self.prog_skill_increase {
                    char_stats["prog_skill_increase"] = json!(v);
                }
                if let Some(v) = self.prog_tempest {
                    if let Some(prog) = char_stats.get_mut("prog") {
                        if let Some(p) = prog.as_f64() {
                            *prog = json!(p + v);
                        }
                    }
                    char_stats["prog_tempest"] = json!(v);
                }
                r.insert("char_stats".into(), char_stats.clone());
                if let Some(v) = self.kanae_added_progress {
                    r.insert("kanae_added_progress".into(), json!(v));
                }
                if let Some(v) = self.kanae_stored_progress {
                    r.insert("kanae_stored_progress".into(), json!(v));
                }
                r.insert(
                    "partner_adjusted_prog".into(),
                    json!(self.partner_adjusted_prog()),
                );
                // user_map.steps for world mode
                if let Some(map_obj) = r.get_mut("user_map") {
                    map_obj["steps"] = json!(user
                        .current_map
                        .steps_for_climbing()
                        .iter()
                        .map(|s| s.to_dict())
                        .collect::<Vec<_>>());
                }
            }
            WorldKind::Beyond | WorldKind::Breached => {
                r.insert(
                    "pre_boost_progress".into(),
                    json!(self.progress_normalized(map, up) * up.fragment_multiply as f64 / 100.0),
                );
                if let Some(v) = self.over_skill_increase {
                    char_stats["over_skill_increase"] = json!(v);
                }
                r.insert("char_stats".into(), char_stats.clone());
                if let Some(map_obj) = r.get_mut("user_map") {
                    map_obj["steps"] = json!(user.current_map.steps_for_climbing().len());
                }
                r.insert(
                    "affinity_multiply".into(),
                    json!(self.affinity_multiplier(map)),
                );
                if up.beyond_boost_gauge_usage != 0 {
                    r.insert(
                        "beyond_boost_gauge_usage".into(),
                        json!(up.beyond_boost_gauge_usage),
                    );
                }
                if self.kind == WorldKind::Breached {
                    r.insert("new_law_multiply".into(), json!(self.new_law_multiply(map)));
                }
            }
        }
        Value::Object(r)
    }
}
