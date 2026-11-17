//! Global constants, ported from core/constant.py.

use std::collections::HashMap;
use std::sync::OnceLock;

pub const ARCAEA_SERVER_VERSION: &str = "v2.12.1.20";
pub const ARCAEA_DATABASE_VERSION: &str = "v2.12.1.23";
pub const ARCAEA_LOG_DATABASE_VERSION: &str = "v1.3";

pub const BAN_TIME: &[i64] = &[1, 3, 7, 15, 31];

pub const MAX_STAMINA: i64 = 12;

/// insight_state toggle cycle: 3 active, 4 inactive, 5 active-selectable, 6 inactive-selectable
pub const INSIGHT_TOGGLE_STATES: &[i64] = &[3, 4, 5, 6];

pub const STAMINA_RECOVER_TICK: i64 = 1_800_000; // ms
pub const FRAGSTAM_RECOVER_TICK: i64 = 23 * 3600 * 1000; // ms

pub const COURSE_STAMINA_COST: i64 = 4;

pub const CORE_EXP: i64 = 250;

pub const WORLD_VALUE_NAME_ENUM: &[&str] = &["frag", "prog", "over"];

pub const FREE_PACK_NAME: &str = "base";
pub const SINGLE_PACK_NAME: &str = "single";

pub const ETO_UNCAP_BONUS_PROGRESS: i64 = 7;
pub const LUNA_UNCAP_BONUS_PROGRESS: i64 = 7;
pub const AYU_UNCAP_BONUS_PROGRESS: i64 = 5;
pub const SKILL_FATALIS_WORLD_LOCKED_TIME: i64 = 3_600_000;
pub const FATALIS_MAX_VALUE: f64 = 100.0;
pub const SKILL_MIKA_SONGS: &[&str] = &[
    "aprilshowers",
    "seventhsense",
    "oshamascramble",
    "breakbreak",
    "straightintolights",
    "virtus",
    "yomibitoshirazu",
    "amazingmightyyyy",
    "cycles",
    "maxrage",
    "infinity",
    "temptation",
];

pub const MY_RANK_MAX_LOCAL_POSITION: i64 = 5;
pub const MY_RANK_MAX_GLOBAL_POSITION: i64 = 9999;

pub const LOG_TABLE_PREFIX: &str = "log_";
pub const DELETED_TABLE_PREFIX: &str = "deleted_";

pub const LRU_CACHE_MAX_GET_BUNDLES: usize = 256;
pub const LRU_CACHE_MAX_SONG_FILE_NAMES: usize = 4096;
pub const LRU_CACHE_MAX_WORLD_INFO: usize = 1024;

pub const LINKPLAY_UNLOCK_LENGTH: usize = 1024; // bytes
pub const LINKPLAY_TIMEOUT_SECS: u64 = 5;
pub const LINKPLAY_TCP_MAX_LENGTH: usize = 0x0FFF_FFFF;

pub const LINKPLAY_MATCH_GET_ROOMS_INTERVAL_SECS: u64 = 4;
pub const LINKPLAY_MATCH_PTT_ABS: &[i64] = &[50, 200, 500, 1000, 2000, 5000, 10000, 20000];
pub const LINKPLAY_MATCH_UNLOCK_MIN: &[i64] = &[1000, 800, 500, 300, 200, 100, 50, 1];
pub const LINKPLAY_MATCH_TIMEOUT_SECS: u64 = 15;
pub const LINKPLAY_MATCH_MEMORY_CLEAN_INTERVAL_SECS: u64 = 60;

/// FINALE_SWITCH from core/constant.py (used by save full unlock).
pub const FINALE_SWITCH: &[(u64, u64)] = &[
    (0x0015F0, 0x00B032),
    (0x014C9A, 0x014408),
    (0x062585, 0x02783B),
    (0x02429E, 0x0449A4),
    (0x099C9C, 0x07CFB4),
    (0x0785BF, 0x019B2C),
    (0x0EFF43, 0x0841BF),
    (0x07C88B, 0x0DE9FC),
    (0x000778, 0x064815),
    (0x0E62E3, 0x079F02),
    (0x0188FE, 0x0923EB),
    (0x0E06CD, 0x0E1A26),
    (0x00669E, 0x0C8BE1),
    (0x0BEB7A, 0x05D635),
    (0x040E6F, 0x0B465B),
    (0x0568EC, 0x07ED2B),
    (0x189614, 0x00A3D2),
    (0x62D98D, 0x45E5CA),
    (0x6D8769, 0x473F0E),
    (0x922E4F, 0x667D6C),
    (0x021F5C, 0x298839),
    (0x2A1201, 0x49FB7E),
    (0x158B81, 0x8D905D),
    (0x2253A5, 0x7E7067),
    (0x3BEF79, 0x9368E9),
    (0x00669E, 0x0C8BE1),
    (0x0BEB7A, 0x05D635),
    (0x040E6F, 0x0B465B),
    (0x756276, 0x55CD57),
    (0x130055, 0x7010E7),
    (0x55E28D, 0x4477FB),
    (0x5E99CB, 0x81060E),
    (0x7F43A4, 0x8FEC56),
    (0x69412F, 0x32735C),
    (0x8FF846, 0x14B5A1),
    (0x8716BE, 0x5C78BE),
    (0x62ED0E, 0x348E4B),
    (0x4B20C8, 0x56E0C3),
    (0x0AF6BC, 0x872441),
    (0x8825BC, 0x94B315),
    (0x792784, 0x5B2C8E),
    (0x1AE3A7, 0x688E97),
    (0x0D630F, 0x06BE78),
    (0x792784, 0x5B2C8E),
    (0x314869, 0x41CCC1),
    (0x311934, 0x24DD94),
    (0x190EDB, 0x33993D),
    (0x25F5C5, 0x15FAE6),
    (0x18CA10, 0x1B761A),
    (0x51BE82, 0x120089),
    (0x51D3B6, 0x2C29A2),
    (0x402075, 0x4A89B2),
    (0x00697B, 0x0E6497),
    (0x6D872D, 0x618AE7),
    (0x3DC0BE, 0x4E2AC8),
    (0x8C6ACF, 0x9776CF),
    (0x84673B, 0x5CA060),
    (0x4B05EC, 0x97FDFE),
    (0x207258, 0x02BB9B),
    (0x20A9EE, 0x1BA4BB),
    (0x503D21, 0x6A41D0),
    (0x1C256C, 0x6DD3BC),
    (0x6E4E0C, 0x89FDAA),
    (0x3C5F95, 0x3BA786),
    (0x0FEA5, 0x2E4CA),
    (0x7BF653, 0x4BEFD11),
    (0x46BEA7B, 0x11D3684),
    (0x8BFB04, 0xA83D6C1),
    (0x5D6FC5, 0xAB97EF),
    (0x237206D, 0xDFEF2),
    (0xA3DEE, 0x6CB300),
    (0xA35687B, 0xE456CDEA),
];

pub const STICKER_UNLOCK_KEYS: &[&str] = &[
    "stickerUnlockKey12_challenge",
    "stickerUnlockKey13_challenge",
    "stickerUnlockKey14_challenge",
    "stickerUnlockKey15_challenge",
    "stickerUnlockKey16_challenge",
    "stickerUnlockKey17_challenge",
    "stickerUnlockKey18_challenge",
    "stickerUnlockKey19_challenge",
    "stickerUnlockKey20_challenge",
    "stickerUnlockKey21_challenge",
    "stickerUnlockKey22_challenge",
    "stickerUnlockKey23_challenge",
];

/// Constant.LEVEL_STEPS
pub fn level_steps() -> &'static HashMap<i64, i64> {
    static LEVEL_STEPS: OnceLock<HashMap<i64, i64>> = OnceLock::new();
    LEVEL_STEPS.get_or_init(|| {
        HashMap::from([
            (1, 0),
            (2, 50),
            (3, 100),
            (4, 150),
            (5, 200),
            (6, 300),
            (7, 450),
            (8, 650),
            (9, 900),
            (10, 1200),
            (11, 1600),
            (12, 2100),
            (13, 2700),
            (14, 3400),
            (15, 4200),
            (16, 5100),
            (17, 6100),
            (18, 7200),
            (19, 8500),
            (20, 10000),
            (21, 11500),
            (22, 13000),
            (23, 14500),
            (24, 16000),
            (25, 17500),
            (26, 19000),
            (27, 20500),
            (28, 22000),
            (29, 23500),
            (30, 25000),
        ])
    })
}

// 下载限流常量在 Rust 版本直接读 config；此处保留含义注释。
// SKILL_IDS 列表 (api/constant.py) 只用于前端参考，服务端逻辑未引用，不再迁移。

/// api/constant.py SKILL_IDS (validated on character updates).
pub const SKILL_IDS: &[&str] = &[
    "gauge_easy",
    "note_mirror",
    "gauge_hard",
    "frag_plus_10_pack_stellights",
    "gauge_easy|frag_plus_15_pst&prs",
    "gauge_hard|fail_frag_minus_100",
    "frag_plus_5_side_light",
    "visual_hide_hp",
    "frag_plus_5_side_conflict",
    "challenge_fullcombo_0gauge",
    "gauge_overflow",
    "gauge_easy|note_mirror",
    "note_mirror",
    "visual_tomato_pack_tonesphere",
    "frag_rng_ayu",
    "gaugestart_30|gaugegain_70",
    "combo_100-frag_1",
    "audio_gcemptyhit_pack_groovecoaster",
    "gauge_saya",
    "gauge_chuni",
    "kantandeshou",
    "gauge_haruna",
    "frags_nono",
    "gauge_pandora",
    "gauge_regulus",
    "omatsuri_daynight",
    "sometimes(note_mirror|frag_plus_5)",
    "scoreclear_aa|visual_scoregauge",
    "gauge_tempest",
    "gauge_hard",
    "gauge_ilith_summer",
    "frags_kou",
    "visual_ink",
    "shirabe_entry_fee",
    "frags_yume",
    "note_mirror|visual_hide_far",
    "frags_ongeki",
    "gauge_areus",
    "gauge_seele",
    "gauge_isabelle",
    "gauge_exhaustion",
    "skill_lagrange",
    "gauge_safe_10",
    "frags_nami",
    "skill_elizabeth",
    "skill_lily",
    "skill_kanae_midsummer",
    "eto_uncap",
    "luna_uncap",
    "frags_preferred_song",
    "visual_ghost_skynotes",
    "ayu_uncap",
    "skill_vita",
    "skill_fatalis",
    "skill_reunion",
    "frags_ongeki_slash",
    "frags_ongeki_hard",
    "skill_amane",
    "skill_kou_winter",
    "gauge_hard|note_mirror",
    "skill_shama",
    "skill_milk",
    "skill_shikoku",
    "skill_mika",
    "ilith_awakened_skill",
    "skill_mithra",
    "skill_toa",
    "skill_insight_konzetsu",
    "skill_ilith_halloween",
    "skill_stream_palette",
];
