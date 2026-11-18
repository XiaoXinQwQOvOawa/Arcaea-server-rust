//! User / login / register / auth / info, ported from core/user.py.
//!
//! Python models these as a class hierarchy (User -> UserRegister/UserLogin/
//! UserAuth/UserInfo -> UserOnline -> APIUser). In Rust the shared data lives
//! in `UserInfo` and the behaviors are methods / free functions taking an
//! explicit connection.

use std::sync::OnceLock;

use serde_json::{json, Map as JsonMap, Value};
use sqlx::{MySql, Transaction};

use crate::config::config;
use crate::constant::BAN_TIME;
use crate::core::character::CharacterCore;

use crate::core::login_guard::{check_login_guard, login_guard_ban_message};
use crate::core::score::Score;
use crate::core::world::{Map, Stamina, UserMap};
use crate::db::kv::{get_user_full_unlock, UserKVTable};
use crate::error::{ArcError, ArcResult};
use crate::limiter::ArcLimiter;
use crate::util::{
    b64_encode, now_millis, parse_version, rand_bytes, sha256_digest, sha256_hex, version_cmp,
};

use super::item::{select_all_items_of_type, select_user_items_of_type};

pub type Conn<'a> = &'a mut Transaction<'static, MySql>;

pub const MAX_FRIEND_COUNT: i64 = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FullUnlockFeature {
    Character,
    WorldSong,
    WorldUnlock,
    OnlineBanner,
}

impl FullUnlockFeature {
    pub fn as_str(&self) -> &'static str {
        match self {
            FullUnlockFeature::Character => "character",
            FullUnlockFeature::WorldSong => "world_song",
            FullUnlockFeature::WorldUnlock => "world_unlock",
            FullUnlockFeature::OnlineBanner => "online_banner",
        }
    }
}

/// Cached full-unlock flag read (User._full_unlock_of).
pub async fn user_full_unlock(conn: Conn<'_>, user_id: i64, feature: FullUnlockFeature) -> bool {
    get_user_full_unlock(conn, Some(user_id), feature.as_str()).await
}

pub fn hash_pwd(password: &str) -> String {
    sha256_hex(password.as_bytes())
}

// ---------------- rate limiters (class-level in Python) ----------------

fn game_login_limiter() -> &'static ArcLimiter {
    static L: OnceLock<ArcLimiter> = OnceLock::new();
    L.get_or_init(|| ArcLimiter::new(&config().game_login_rate_limit, "game_login"))
}

fn register_ip_limiter() -> &'static ArcLimiter {
    static L: OnceLock<ArcLimiter> = OnceLock::new();
    L.get_or_init(|| ArcLimiter::new(&config().game_register_ip_rate_limit, "game_register_ip"))
}

fn register_device_limiter() -> &'static ArcLimiter {
    static L: OnceLock<ArcLimiter> = OnceLock::new();
    L.get_or_init(|| {
        ArcLimiter::new(
            &config().game_register_device_rate_limit,
            "game_register_device",
        )
    })
}

pub async fn code_get_id(conn: Conn<'_>, user_code: &str) -> ArcResult<i64> {
    let row: Option<(i64,)> = sqlx::query_as("select user_id from user where user_code = ?")
        .bind(user_code)
        .fetch_optional(&mut **conn)
        .await?;
    row.map(|r| r.0)
        .ok_or_else(|| ArcError::no_data("No user.").with_code(401).api(-3))
}

// ---------------- row / user data ----------------

#[derive(Debug, sqlx::FromRow)]
pub struct UserRow {
    pub user_id: i64,
    pub name: Option<String>,
    pub password: Option<String>,
    pub join_date: Option<String>,
    pub user_code: Option<String>,
    pub rating_ptt: Option<f64>,
    pub character_id: Option<i64>,
    pub is_skill_sealed: Option<i64>,
    pub is_char_uncapped: Option<i64>,
    pub is_char_uncapped_override: Option<i64>,
    pub is_hide_rating: Option<i64>,
    pub song_id: Option<String>,
    pub difficulty: Option<i64>,
    pub score: Option<i64>,
    pub shiny_perfect_count: Option<i64>,
    pub perfect_count: Option<i64>,
    pub near_count: Option<i64>,
    pub miss_count: Option<i64>,
    pub health: Option<i64>,
    pub modifier: Option<i64>,
    pub time_played: Option<i64>,
    pub clear_type: Option<i64>,
    pub rating: Option<f64>,
    pub favorite_character: Option<i64>,
    pub max_stamina_notification_enabled: Option<i64>,
    pub current_map: Option<String>,
    pub ticket: Option<i64>,
    pub prog_boost: Option<i64>,
    pub email: Option<String>,
    pub world_rank_score: Option<i64>,
    pub ban_flag: Option<String>,
    pub next_fragstam_ts: Option<i64>,
    pub max_stamina_ts: Option<i64>,
    pub stamina: Option<i64>,
    pub world_mode_locked_end_ts: Option<i64>,
    pub beyond_boost_gauge: Option<f64>,
    pub kanae_stored_prog: Option<f64>,
    pub mp_notification_enabled: Option<i64>,
    pub insight_state: Option<i64>,
    pub custom_banner: Option<String>,
    pub is_allow_marketing_email: Option<i64>,
    pub is_profile_public: Option<i64>,
    pub showcase_characters: Option<String>,
}

#[derive(Debug, Clone)]
pub struct UserInfo {
    pub user_id: i64,
    pub name: String,
    pub email: String,
    pub password: String,
    pub user_code: String,
    pub join_date: i64,
    /// real rating value (rating_ptt column)
    pub rating_ptt_real: f64,
    pub ticket: i64,
    pub world_rank_score: Option<i64>,
    pub ban_flag: String,
    pub is_allow_marketing_email: bool,

    pub character: CharacterCore,
    pub favorite_character: Option<CharacterCore>,
    pub is_skill_sealed: bool,
    pub is_hide_rating: bool,

    pub recent_score: Score,

    pub max_stamina_notification_enabled: bool,
    pub mp_notification_enabled: bool,
    pub prog_boost: i64,
    pub beyond_boost_gauge: f64,
    pub kanae_stored_prog: f64,
    pub next_fragstam_ts: i64,
    pub world_mode_locked_end_ts: i64,
    pub current_map: UserMap,
    pub stamina: Stamina,
    pub insight_state: i64,
    pub custom_banner: String,
    pub is_profile_public: bool,
    pub showcase_characters: Vec<i64>,

    pub is_skill_sealed_set: bool, // whether character stat was loaded
}

impl Default for UserInfo {
    fn default() -> Self {
        Self {
            user_id: 0,
            name: String::new(),
            email: String::new(),
            password: String::new(),
            user_code: String::new(),
            join_date: 0,
            rating_ptt_real: 0.0,
            ticket: 0,
            world_rank_score: None,
            ban_flag: String::new(),
            is_allow_marketing_email: false,
            character: CharacterCore::new(0),
            favorite_character: None,
            is_skill_sealed: false,
            is_hide_rating: false,
            recent_score: Score::default(),
            max_stamina_notification_enabled: false,
            mp_notification_enabled: true,
            prog_boost: 0,
            beyond_boost_gauge: 0.0,
            kanae_stored_prog: 0.0,
            next_fragstam_ts: 0,
            world_mode_locked_end_ts: -1,
            current_map: UserMap::default(),
            stamina: Stamina::default(),
            insight_state: 4,
            custom_banner: String::new(),
            is_profile_public: false,
            showcase_characters: vec![-1, -1, -1],
            is_skill_sealed_set: false,
        }
    }
}

impl UserInfo {
    pub fn new(user_id: i64) -> Self {
        Self {
            user_id,
            ..Default::default()
        }
    }

    /// rating_ptt (1000x since v7.0.0).
    pub fn rating_ptt(&self) -> i64 {
        (self.rating_ptt_real * 1000.0).round() as i64
    }

    pub fn hash_pwd(&self) -> String {
        hash_pwd(&self.password)
    }

    pub async fn is_insight_enabled(&mut self, _conn: Conn<'_>) -> ArcResult<bool> {
        Ok(self.insight_state == 3 || self.insight_state == 5)
    }

    /// UserInfo.select_user
    pub async fn select_user(&mut self, conn: Conn<'_>) -> ArcResult<()> {
        let row: Option<UserRow> = sqlx::query_as("select * from user where user_id = ?")
            .bind(self.user_id)
            .fetch_optional(&mut **conn)
            .await?;
        let row = row.ok_or_else(|| ArcError::no_data("No user.").api(-3))?;
        self.from_row(&row);
        Ok(())
    }

    /// UserInfo.from_list
    pub fn from_row(&mut self, x: &UserRow) {
        if self.user_id == 0 {
            self.user_id = x.user_id;
        }
        self.name = x.name.clone().unwrap_or_default();
        self.join_date = x
            .join_date
            .as_deref()
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        self.user_code = x.user_code.clone().unwrap_or_default();
        self.rating_ptt_real = x.rating_ptt.unwrap_or(0.0);

        self.character = CharacterCore::new(x.character_id.unwrap_or(0));
        self.is_skill_sealed = x.is_skill_sealed.unwrap_or(0) == 1;
        self.character.is_uncapped = x.is_char_uncapped.unwrap_or(0) == 1;
        self.character.is_uncapped_override = x.is_char_uncapped_override.unwrap_or(0) == 1;
        self.is_hide_rating = x.is_hide_rating.unwrap_or(0) == 1;

        self.recent_score.song.song_id = x.song_id.clone();
        self.recent_score.song.difficulty = x.difficulty;
        self.recent_score.set_score(
            x.score,
            x.shiny_perfect_count,
            x.perfect_count,
            x.near_count,
            x.miss_count,
            x.health,
            x.modifier,
            x.time_played,
            x.clear_type,
        );
        self.recent_score.rating = x.rating.unwrap_or(0.0);

        self.favorite_character = match x.favorite_character {
            Some(-1) | None => None,
            Some(id) => Some(CharacterCore::new(id)),
        };
        self.max_stamina_notification_enabled =
            x.max_stamina_notification_enabled.unwrap_or(0) == 1;
        self.current_map = UserMap::new(x.current_map.clone().unwrap_or_default(), self.user_id);
        self.ticket = x.ticket.unwrap_or(0);
        self.prog_boost = x.prog_boost.unwrap_or(0);
        self.email = x.email.clone().unwrap_or_default();
        self.world_rank_score = x.world_rank_score.or(Some(0));
        self.ban_flag = x.ban_flag.clone().unwrap_or_default();
        self.next_fragstam_ts = x.next_fragstam_ts.unwrap_or(0);
        self.stamina.set_value(x.max_stamina_ts, x.stamina);
        self.world_mode_locked_end_ts = x.world_mode_locked_end_ts.unwrap_or(-1);
        self.beyond_boost_gauge = x.beyond_boost_gauge.unwrap_or(0.0);
        self.kanae_stored_prog = x.kanae_stored_prog.unwrap_or(0.0);
        self.mp_notification_enabled = x.mp_notification_enabled.map(|v| v == 1).unwrap_or(true);
        self.insight_state = x.insight_state.unwrap_or(4);
        self.custom_banner = x.custom_banner.clone().unwrap_or_default();
        self.is_allow_marketing_email = x.is_allow_marketing_email.unwrap_or(0) == 1;
        self.is_profile_public = x.is_profile_public.unwrap_or(0) == 1;

        self.showcase_characters = x
            .showcase_characters
            .as_deref()
            .and_then(|s| serde_json::from_str::<Vec<i64>>(s).ok())
            .filter(|v| v.len() == 3)
            .unwrap_or_else(|| vec![-1, -1, -1]);
        self.is_skill_sealed_set = true;
    }

    /// UserInfo.select_user_about_current_map
    pub async fn select_user_about_current_map(&mut self, conn: Conn<'_>) -> ArcResult<()> {
        let row: Option<(Option<String>,)> =
            sqlx::query_as("select current_map from user where user_id = ?")
                .bind(self.user_id)
                .fetch_optional(&mut **conn)
                .await?;
        if let Some((map_id,)) = row {
            self.current_map = UserMap::new(map_id.unwrap_or_default(), self.user_id);
        }
        Ok(())
    }

    /// UserInfo.select_user_about_stamina
    pub async fn select_user_about_stamina(&mut self, conn: Conn<'_>) -> ArcResult<()> {
        let row: Option<(Option<i64>, Option<i64>)> =
            sqlx::query_as("select max_stamina_ts, stamina from user where user_id = ?")
                .bind(self.user_id)
                .fetch_optional(&mut **conn)
                .await?;
        let (ts, stamina) = row.ok_or_else(|| ArcError::no_data("No user.").api(-3))?;
        self.stamina.set_value(ts, stamina);
        Ok(())
    }

    /// UserInfo.select_user_about_character
    pub async fn select_user_about_character(&mut self, conn: Conn<'_>) -> ArcResult<()> {
        let row: Option<(
            Option<String>,
            Option<i64>,
            Option<i64>,
            Option<i64>,
            Option<i64>,
            Option<i64>,
        )> = sqlx::query_as(
            "select name, character_id, is_skill_sealed, is_char_uncapped, is_char_uncapped_override, favorite_character from user where user_id = ?",
        )
        .bind(self.user_id)
        .fetch_optional(&mut **conn)
        .await?;
        let (name, character_id, sealed, uncapped, override_, favorite) =
            row.ok_or_else(|| ArcError::no_data("No user.").api(-3))?;
        self.name = name.unwrap_or_default();
        self.character = CharacterCore::new(character_id.unwrap_or(0));
        self.is_skill_sealed = sealed.unwrap_or(0) == 1;
        self.character.is_uncapped = uncapped.unwrap_or(0) == 1;
        self.character.is_uncapped_override = override_.unwrap_or(0) == 1;
        self.favorite_character = match favorite {
            Some(-1) | None => None,
            Some(id) => Some(CharacterCore::new(id)),
        };
        Ok(())
    }

    /// UserInfo.select_user_about_world_play
    pub async fn select_user_about_world_play(&mut self, conn: Conn<'_>) -> ArcResult<()> {
        let row: Option<(
            Option<i64>,
            Option<i64>,
            Option<i64>,
            Option<i64>,
            Option<i64>,
            Option<i64>,
            Option<String>,
            Option<i64>,
            Option<f64>,
            Option<f64>,
        )> = sqlx::query_as(
            "select character_id, max_stamina_ts, stamina, is_skill_sealed, is_char_uncapped, is_char_uncapped_override, current_map, world_mode_locked_end_ts, beyond_boost_gauge, kanae_stored_prog from user where user_id=?",
        )
        .bind(self.user_id)
        .fetch_optional(&mut **conn)
        .await?;
        let (
            character_id,
            max_stamina_ts,
            stamina,
            sealed,
            uncapped,
            override_,
            map,
            locked,
            gauge,
            kanae,
        ) = row.ok_or_else(|| ArcError::no_data("No user.").api(-3))?;
        self.character = CharacterCore::new(character_id.unwrap_or(0));
        self.stamina.set_value(max_stamina_ts, stamina);
        self.is_skill_sealed = sealed.unwrap_or(0) == 1;
        self.character.is_uncapped = uncapped.unwrap_or(0) == 1;
        self.character.is_uncapped_override = override_.unwrap_or(0) == 1;
        self.current_map = UserMap::new(map.unwrap_or_default(), self.user_id);
        self.world_mode_locked_end_ts = locked.unwrap_or(-1);
        self.beyond_boost_gauge = gauge.unwrap_or(0.0);
        self.kanae_stored_prog = kanae.unwrap_or(0.0);
        Ok(())
    }

    /// UserInfo.select_user_about_link_play
    pub async fn select_user_about_link_play(&mut self, conn: Conn<'_>) -> ArcResult<()> {
        let row: Option<(Option<String>, Option<f64>, Option<i64>)> =
            sqlx::query_as("select name, rating_ptt, is_hide_rating from user where user_id=?")
                .bind(self.user_id)
                .fetch_optional(&mut **conn)
                .await?;
        let (name, rating, hide) = row.ok_or_else(|| ArcError::no_data("No user.").api(-3))?;
        self.name = name.unwrap_or_default();
        self.rating_ptt_real = rating.unwrap_or(0.0);
        self.is_hide_rating = hide.unwrap_or(0) == 1;
        Ok(())
    }

    /// UserInfo.select_user_about_profile
    pub async fn select_user_about_profile(&mut self, conn: Conn<'_>) -> ArcResult<()> {
        let row: Option<(Option<String>, Option<i64>)> =
            sqlx::query_as("select custom_banner, is_profile_public from user where user_id=?")
                .bind(self.user_id)
                .fetch_optional(&mut **conn)
                .await?;
        let (banner, public) = row.ok_or_else(|| ArcError::no_data("No user.").api(-3))?;
        self.custom_banner = banner.unwrap_or_default();
        self.is_profile_public = public.unwrap_or(0) == 1;
        Ok(())
    }

    /// UserInfo.characters_list
    pub async fn characters_list(&mut self, conn: Conn<'_>) -> ArcResult<Vec<i64>> {
        let full = user_full_unlock(conn, self.user_id, FullUnlockFeature::Character).await;
        crate::core::character::select_user_character_ids(conn, self.user_id, full).await
    }

    pub async fn owns_character(&mut self, conn: Conn<'_>, character_id: i64) -> ArcResult<bool> {
        let full = user_full_unlock(conn, self.user_id, FullUnlockFeature::Character).await;
        Ok(crate::core::character::owns_character(conn, self.user_id, character_id, full).await)
    }

    /// UserInfo.ensure_character_owned
    pub async fn ensure_character_owned(
        &mut self,
        conn: Conn<'_>,
        character_list: &[i64],
    ) -> ArcResult<i64> {
        let current = self.character.character_id;
        let id = crate::core::character::ensure_character_owned(
            conn,
            self.user_id,
            character_list,
            Some(current),
        )
        .await?;
        if id != current {
            self.character = CharacterCore::new(id);
            self.character.is_uncapped = false;
            self.character.is_uncapped_override = false;
        }
        Ok(id)
    }

    /// UserInfo.character_displayed: favorite if owned else current.
    pub async fn character_displayed(&mut self, conn: Conn<'_>) -> ArcResult<CharacterCore> {
        let fav_id = self.favorite_character.as_ref().map(|f| f.character_id);
        if let Some(fav_id) = fav_id {
            if self.owns_character(conn, fav_id).await? {
                let mut ch = CharacterCore::new(fav_id);
                let full = user_full_unlock(conn, self.user_id, FullUnlockFeature::Character).await;
                ch.select_uncap_condition(conn, self.user_id, full).await?;
                return Ok(ch);
            }
        }
        Ok(self.character.clone())
    }

    /// UserInfo.friend_ids
    pub async fn friend_ids(&self, conn: Conn<'_>) -> ArcResult<Vec<i64>> {
        let rows: Vec<(i64,)> =
            sqlx::query_as("select user_id_other from friend where user_id_me = ?")
                .bind(self.user_id)
                .fetch_all(&mut **conn)
                .await?;
        Ok(rows.into_iter().map(|r| r.0).collect())
    }

    /// UserInfo.friends
    pub async fn friends(&mut self, conn: Conn<'_>) -> ArcResult<Vec<Value>> {
        let mut result = Vec::new();
        let ids = self.friend_ids(conn).await?;
        for friend_id in ids {
            let mutual: (i64,) = sqlx::query_as(
                "select exists(select * from friend where user_id_me = ? and user_id_other = ?)",
            )
            .bind(friend_id)
            .bind(self.user_id)
            .fetch_one(&mut **conn)
            .await?;

            let mut you = UserInfo::new(friend_id);
            you.select_user(conn).await?;

            let mut character = match &you.favorite_character {
                Some(f) => CharacterCore::new(f.character_id),
                None => you.character.clone(),
            };
            let full = user_full_unlock(conn, friend_id, FullUnlockFeature::Character).await;
            character
                .select_uncap_condition(conn, friend_id, full)
                .await
                .ok();

            let rating = if you.is_hide_rating {
                -1
            } else {
                you.rating_ptt()
            };
            let recent = you.recent_score_list(conn).await?;

            let mut d = JsonMap::new();
            d.insert("is_mutual".into(), json!(mutual.0 == 1));
            d.insert(
                "is_char_uncapped_override".into(),
                json!(character.is_uncapped_override),
            );
            d.insert("is_char_uncapped".into(), json!(character.is_uncapped));
            d.insert("is_skill_sealed".into(), json!(you.is_skill_sealed));
            d.insert("rating".into(), json!(rating));
            d.insert("join_date".into(), json!(you.join_date));
            d.insert("character".into(), json!(character.character_id));
            d.insert("recent_score".into(), json!(recent));
            d.insert("name".into(), json!(you.name));
            d.insert("user_id".into(), json!(you.user_id));
            d.insert("is_profile_public".into(), json!(you.is_profile_public));
            if you.is_profile_public {
                d.insert("custom_banner".into(), json!(you.custom_banner));
            }
            result.push(Value::Object(d));
        }
        // sort by recent_score[0].time_played desc
        result.sort_by_key(|item| {
            std::cmp::Reverse(
                item.get("recent_score")
                    .and_then(|v| v.get(0))
                    .and_then(|v| v.get("time_played"))
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0),
            )
        });
        Ok(result)
    }

    /// UserInfo.recent_score_list
    pub async fn recent_score_list(&mut self, conn: Conn<'_>) -> ArcResult<Vec<Value>> {
        if self.name.is_empty() {
            self.select_user(conn).await?;
        }
        let song_id = match self.recent_score.song.song_id.clone() {
            Some(s) if !s.is_empty() => s,
            _ => return Ok(vec![]),
        };
        let difficulty = self.recent_score.song.difficulty.unwrap_or(0);
        let table = crate::core::download::score_table_for(&song_id);
        let __sql1 = format!(
            "select best_clear_type from {table} where user_id=? and song_id=? and difficulty=?"
        );
        let row: Option<(Option<i64>,)> = sqlx::query_as(&__sql1)
            .bind(self.user_id)
            .bind(&song_id)
            .bind(difficulty)
            .fetch_optional(&mut **conn)
            .await?;
        let best_clear_type = row
            .and_then(|r| r.0)
            .unwrap_or(self.recent_score.clear_type.unwrap_or(0));

        let mut r = self.recent_score.to_dict();
        r["best_clear_type"] = json!(best_clear_type);
        Ok(vec![r])
    }

    /// UserInfo.global_rank
    pub async fn global_rank(&mut self, conn: Conn<'_>) -> ArcResult<i64> {
        if !config().enable_world_rank {
            return Ok(-1);
        }
        let score = match self.world_rank_score {
            Some(s) => s,
            None => {
                let row: Option<(Option<i64>,)> =
                    sqlx::query_as("select world_rank_score from user where user_id=?")
                        .bind(self.user_id)
                        .fetch_optional(&mut **conn)
                        .await?;
                let v = row.and_then(|r| r.0).unwrap_or(0);
                self.world_rank_score = Some(v);
                v
            }
        };
        if score == 0 {
            return Ok(0);
        }
        let row: (i64,) = sqlx::query_as("select count(*) from user where world_rank_score > ?")
            .bind(score)
            .fetch_one(&mut **conn)
            .await?;
        if row.0 < config().world_rank_max {
            Ok(row.0 + 1)
        } else {
            Ok(0)
        }
    }

    /// UserInfo.update_global_rank
    pub async fn update_global_rank(&mut self, conn: Conn<'_>) -> ArcResult<()> {
        let row: Option<(Option<f64>,)> = sqlx::query_as(
            "with user_scores as (
                select song_id, difficulty, score_v2 from best_score where user_id = ? and difficulty in (2, 3, 4)
            )
            select sum(a) from(
                select sum(score_v2) as a from user_scores where difficulty = 2 and song_id in (select song_id from chart where rating_ftr > 0)
                union
                select sum(score_v2) as a from user_scores where difficulty = 3 and song_id in (select song_id from chart where rating_byn > 0)
                union
                select sum(score_v2) as a from user_scores where difficulty = 4 and song_id in (select song_id from chart where rating_etr > 0)
            ) as world_scores",
        )
        .bind(self.user_id)
        .fetch_optional(&mut **conn)
        .await?;
        let sum = match row.and_then(|r| r.0) {
            Some(v) => v,
            None => return Ok(()),
        };
        let world_rank_score = sum as i64;
        sqlx::query("update user set world_rank_score = ? where user_id = ?")
            .bind(world_rank_score)
            .bind(self.user_id)
            .execute(&mut **conn)
            .await?;
        self.world_rank_score = Some(world_rank_score);
        Ok(())
    }

    /// UserInfo.update_user_world_complete_info
    pub async fn update_user_world_complete_info(&mut self, conn: Conn<'_>) -> ArcResult<()> {
        let chapters = crate::core::world::map_parser_chapters_without_repeatable();
        for (chapter_id, map_ids) in chapters {
            if map_ids.is_empty() {
                continue;
            }
            let placeholders = vec!["?"; map_ids.len()].join(",");
            let __sql2 = format!(
                "select map_id, curr_position from user_world where user_id = ? and map_id in ({placeholders})"
            );
            let mut q = sqlx::query_as::<_, (String, i64)>(&__sql2).bind(self.user_id);
            for m in &map_ids {
                q = q.bind(m);
            }
            let rows = q.fetch_all(&mut **conn).await.unwrap_or_default();
            let mut n = 0i64;
            for (map_id, curr_position) in rows {
                let step_count = crate::core::world::map_parser_step_count(&map_id);
                if let Some(sc) = step_count {
                    if curr_position == sc - 1 {
                        n += 1;
                    }
                }
            }
            let mut kvd = UserKVTable::new(conn, self.user_id, "world");
            kvd.set("chapter_complete_count", &n.to_string(), chapter_id)
                .await?;
        }
        // SUM() over an INT column is DECIMAL in MySQL/MariaDB, so cast it
        // back to an integer before decoding into i64.
        let row: Option<(Option<i64>,)> = sqlx::query_as(
            "select cast(sum(curr_position) + count(*) as signed) from user_world where user_id = ?",
        )
        .bind(self.user_id)
        .fetch_optional(&mut **conn)
        .await?;
        if let Some((v,)) = row {
            let mut kvd = UserKVTable::new(conn, self.user_id, "world");
            kvd.set("total_step_count", &v.unwrap_or(0).to_string(), 0)
                .await?;
        }
        Ok(())
    }

    /// update_user_one_column (whitelist of user table columns).
    pub async fn update_user_column(
        &mut self,
        conn: Conn<'_>,
        column: &str,
        value: Value,
    ) -> ArcResult<()> {
        let sql = format!("update user set {column} = ? where user_id = ?");
        if let Some(v) = value.as_i64() {
            sqlx::query(&sql)
                .bind(v)
                .bind(self.user_id)
                .execute(&mut **conn)
                .await?;
        } else if let Some(b) = value.as_bool() {
            sqlx::query(&sql)
                .bind(if b { 1 } else { 0 })
                .bind(self.user_id)
                .execute(&mut **conn)
                .await?;
        } else {
            sqlx::query(&sql)
                .bind(user_id_value(&value)?)
                .bind(self.user_id)
                .execute(&mut **conn)
                .await?;
        }
        self.apply_column(column, &value);
        Ok(())
    }

    fn apply_column(&mut self, column: &str, value: &Value) {
        match column {
            "insight_state" => self.insight_state = value.as_i64().unwrap_or(0),
            "next_fragstam_ts" => self.next_fragstam_ts = value.as_i64().unwrap_or(0),
            "prog_boost" => self.prog_boost = value.as_i64().unwrap_or(0),
            "world_mode_locked_end_ts" => {
                self.world_mode_locked_end_ts = value.as_i64().unwrap_or(-1)
            }
            "is_hide_rating" => self.is_hide_rating = value.as_bool().unwrap_or(false),
            "is_profile_public" => self.is_profile_public = value.as_bool().unwrap_or(false),
            "custom_banner" => self.custom_banner = value.as_str().unwrap_or_default().to_string(),
            "favorite_character" => {
                self.favorite_character = value
                    .as_i64()
                    .map(CharacterCore::new)
                    .filter(|c| c.character_id != -1);
            }
            "showcase_characters" => {
                if let Some(s) = value.as_str() {
                    if let Ok(v) = serde_json::from_str::<Vec<i64>>(s) {
                        self.showcase_characters = v;
                    }
                }
            }
            _ => {}
        }
    }

    // -------- computed lists --------

    pub async fn cores(&self, conn: Conn<'_>) -> ArcResult<Vec<Value>> {
        let items = select_user_items_of_type(conn, self.user_id, "core").await?;
        Ok(items
            .into_iter()
            .map(|(id, amount)| json!({"core_type": id, "amount": amount}))
            .collect())
    }

    pub async fn singles(&self, conn: Conn<'_>) -> ArcResult<Vec<String>> {
        Ok(select_user_items_of_type(conn, self.user_id, "single")
            .await?
            .into_iter()
            .map(|(id, _)| id)
            .collect())
    }

    pub async fn packs(&self, conn: Conn<'_>) -> ArcResult<Vec<String>> {
        let full = user_full_unlock(conn, self.user_id, FullUnlockFeature::OnlineBanner).await;
        let _ = full;
        Ok(select_user_items_of_type(conn, self.user_id, "pack")
            .await?
            .into_iter()
            .map(|(id, _)| id)
            .collect())
    }

    pub async fn pick_ticket(&self, conn: Conn<'_>) -> ArcResult<i64> {
        let items = select_user_items_of_type(conn, self.user_id, "pick_ticket").await?;
        Ok(items.first().map(|x| x.1).unwrap_or(0))
    }

    pub async fn world_unlocks(&self, conn: Conn<'_>) -> ArcResult<Vec<String>> {
        if user_full_unlock(conn, self.user_id, FullUnlockFeature::WorldUnlock).await {
            return select_all_items_of_type(conn, "world_unlock").await;
        }
        Ok(
            select_user_items_of_type(conn, self.user_id, "world_unlock")
                .await?
                .into_iter()
                .map(|(id, _)| id)
                .collect(),
        )
    }

    pub async fn world_songs(&self, conn: Conn<'_>) -> ArcResult<Vec<String>> {
        if user_full_unlock(conn, self.user_id, FullUnlockFeature::WorldSong).await {
            if config().world_song_full_unlock_without_map {
                return Ok(
                    crate::core::item::select_world_songs_without_map(conn, self.user_id)
                        .await?
                        .into_iter()
                        .map(|(id, _)| id)
                        .collect(),
                );
            }
            return select_all_items_of_type(conn, "world_song").await;
        }
        Ok(select_user_items_of_type(conn, self.user_id, "world_song")
            .await?
            .into_iter()
            .map(|(id, _)| id)
            .collect())
    }

    pub async fn course_banners(&self, conn: Conn<'_>) -> ArcResult<Vec<String>> {
        Ok(
            select_user_items_of_type(conn, self.user_id, "course_banner")
                .await?
                .into_iter()
                .map(|(id, _)| id)
                .collect(),
        )
    }

    pub async fn online_banners(&self, conn: Conn<'_>) -> ArcResult<Vec<String>> {
        if user_full_unlock(conn, self.user_id, FullUnlockFeature::OnlineBanner).await {
            return select_all_items_of_type(conn, "online_banner").await;
        }
        Ok(
            select_user_items_of_type(conn, self.user_id, "online_banner")
                .await?
                .into_iter()
                .map(|(id, _)| id)
                .collect(),
        )
    }

    pub async fn banners(&self, conn: Conn<'_>) -> ArcResult<Vec<String>> {
        let mut b = self.course_banners(conn).await?;
        b.extend(self.online_banners(conn).await?);
        Ok(b)
    }

    /// UserOnline.change_character
    pub async fn change_character(
        &mut self,
        conn: Conn<'_>,
        character_id: i64,
        skill_sealed: bool,
    ) -> ArcResult<()> {
        let list = self.characters_list(conn).await?;
        let character_id = if list.contains(&character_id) {
            character_id
        } else if list.contains(&0) {
            0
        } else {
            list.first().copied().unwrap_or(0)
        };
        let mut ch = CharacterCore::new(character_id);
        let full = user_full_unlock(conn, self.user_id, FullUnlockFeature::Character).await;
        ch.select_uncap_condition(conn, self.user_id, full).await?;
        self.character = ch;
        self.is_skill_sealed = skill_sealed;
        sqlx::query(
            "update user set is_skill_sealed = ?, character_id = ?, is_char_uncapped = ?, is_char_uncapped_override = ? where user_id = ?",
        )
        .bind(if self.is_skill_sealed { 1 } else { 0 })
        .bind(self.character.character_id)
        .bind(if self.character.is_uncapped { 1 } else { 0 })
        .bind(if self.character.is_uncapped_override { 1 } else { 0 })
        .bind(self.user_id)
        .execute(&mut **conn)
        .await?;
        Ok(())
    }

    /// UserOnline.add_friend
    pub async fn add_friend(&self, conn: Conn<'_>, friend_id: i64) -> ArcResult<()> {
        if self.user_id == friend_id {
            return Err(ArcError::friend_error("Add yourself as a friend.").with_code(604));
        }
        let exists: (i64,) = sqlx::query_as(
            "select exists(select * from friend where user_id_me = ? and user_id_other = ?)",
        )
        .bind(self.user_id)
        .bind(friend_id)
        .fetch_one(&mut **conn)
        .await?;
        if exists.0 == 0 {
            sqlx::query("insert into friend values(?,?)")
                .bind(self.user_id)
                .bind(friend_id)
                .execute(&mut **conn)
                .await?;
            Ok(())
        } else {
            Err(ArcError::friend_error("The user has been your friend.").with_code(602))
        }
    }

    /// UserOnline.delete_friend
    pub async fn delete_friend(&self, conn: Conn<'_>, friend_id: i64) -> ArcResult<()> {
        let exists: (i64,) = sqlx::query_as(
            "select exists(select * from friend where user_id_me = ? and user_id_other = ?)",
        )
        .bind(self.user_id)
        .bind(friend_id)
        .fetch_one(&mut **conn)
        .await?;
        if exists.0 == 1 {
            sqlx::query("delete from friend where user_id_me = ? and user_id_other = ?")
                .bind(self.user_id)
                .bind(friend_id)
                .execute(&mut **conn)
                .await?;
            Ok(())
        } else {
            Err(ArcError::friend_error("No user or the user is not your friend.").with_code(401))
        }
    }

    /// UserOnline.change_favorite_character
    pub async fn change_favorite_character(
        &mut self,
        conn: Conn<'_>,
        character_id: i64,
    ) -> ArcResult<()> {
        self.favorite_character = Some(CharacterCore::new(character_id));
        sqlx::query("update user set favorite_character = ? where user_id = ?")
            .bind(character_id)
            .bind(self.user_id)
            .execute(&mut **conn)
            .await?;
        Ok(())
    }

    /// UserOnline.toggle_invasion
    pub async fn toggle_invasion(&mut self, conn: Conn<'_>) -> ArcResult<()> {
        let row: Option<(Option<i64>,)> =
            sqlx::query_as("select insight_state from user where user_id = ?")
                .bind(self.user_id)
                .fetch_optional(&mut **conn)
                .await?;
        let current = row
            .and_then(|r| r.0)
            .ok_or_else(|| ArcError::no_data("No user.").api(-3))?;
        let states = crate::constant::INSIGHT_TOGGLE_STATES;
        let idx = states.iter().position(|&s| s == current).unwrap_or(0);
        let next = states[(idx + 1) % states.len()];
        self.insight_state = next;
        sqlx::query("update user set insight_state = ? where user_id = ?")
            .bind(next)
            .bind(self.user_id)
            .execute(&mut **conn)
            .await?;
        Ok(())
    }

    /// UserOnline.change_profile
    pub async fn change_profile(
        &mut self,
        conn: Conn<'_>,
        is_public: Option<bool>,
        custom_banner: Option<&str>,
        showcase_characters: Option<Vec<i64>>,
    ) -> ArcResult<()> {
        if let Some(public) = is_public {
            self.is_profile_public = public;
            self.update_user_column(conn, "is_profile_public", json!(public))
                .await?;
        }
        if let Some(banner) = custom_banner {
            if !banner.is_empty() && banner != "hidden" {
                let banners = self.banners(conn).await?;
                if !banners.iter().any(|b| b == banner) {
                    return Err(ArcError::input("Invalid banner."));
                }
            }
            self.custom_banner = banner.to_string();
            self.update_user_column(conn, "custom_banner", json!(banner))
                .await?;
        }
        if let Some(showcase) = showcase_characters {
            self.showcase_characters = showcase.clone();
            let s = format!("[{},{},{}]", showcase[0], showcase[1], showcase[2]);
            self.update_user_column(conn, "showcase_characters", json!(s))
                .await?;
        }
        Ok(())
    }

    /// UserInfo.to_dict (the /user/me payload).
    pub async fn to_dict(&mut self, conn: Conn<'_>) -> ArcResult<Value> {
        if self.name.is_empty() {
            self.select_user(conn).await?;
        }
        let character_list = self.characters_list(conn).await?;
        let favorite_character_id = match &self.favorite_character {
            Some(f) if character_list.contains(&f.character_id) => f.character_id,
            _ => -1,
        };
        self.ensure_character_owned(conn, &character_list).await?;

        let full = user_full_unlock(conn, self.user_id, FullUnlockFeature::Character).await;
        let mut character_stats = Vec::new();
        for id in &character_list {
            let mut ch = CharacterCore::new(*id);
            if let Ok(()) = ch.select_character_info(conn, self.user_id, full).await {
                character_stats.push(ch.to_game_dict());
            }
        }

        let friends = self.friends(conn).await?;
        let recent = self.recent_score_list(conn).await?;
        let cores = self.cores(conn).await?;
        let singles = self.singles(conn).await?;
        let packs = self.packs(conn).await?;
        let world_unlocks = self.world_unlocks(conn).await?;
        let world_songs = self.world_songs(conn).await?;
        let course_banners = self.banners(conn).await?;
        let pick_ticket = self.pick_ticket(conn).await?;
        let global_rank = self.global_rank(conn).await?;
        let missions = crate::core::mission::select_all_user_missions(conn, self.user_id).await?;

        let mut curr_available_maps = Vec::new();
        for m in &config().available_map {
            if !crate::core::world::MapParser::is_map_available(m) {
                continue;
            }
            let mut map = Map::new(m.clone());
            let _ = map.select_map_info();
            curr_available_maps.push(map.to_dict());
        }

        Ok(json!({
            "is_aprilfools": config().is_aprilfools,
            "curr_available_maps": curr_available_maps,
            "character_stats": character_stats,
            "friends": friends,
            "settings": {
                "favorite_character": favorite_character_id,
                "is_hide_rating": self.is_hide_rating,
                "max_stamina_notification_enabled": self.max_stamina_notification_enabled,
                "mp_notification_enabled": self.mp_notification_enabled,
                "is_allow_marketing_email": self.is_allow_marketing_email,
            },
            "user_id": self.user_id,
            "name": self.name,
            "user_code": self.user_code,
            "display_name": self.name,
            "ticket": self.ticket,
            "character": self.character.character_id,
            "is_locked_name_duplicate": false,
            "is_skill_sealed": self.is_skill_sealed,
            "current_map": self.current_map.map.map_id,
            "prog_boost": self.prog_boost,
            "beyond_boost_gauge": py_number(self.beyond_boost_gauge),
            "kanae_stored_prog": py_number(self.kanae_stored_prog),
            "next_fragstam_ts": self.next_fragstam_ts,
            "max_stamina_ts": self.stamina.max_stamina_ts,
            "stamina": self.stamina.stamina(),
            "world_unlocks": world_unlocks,
            "world_songs": world_songs,
            "singles": singles,
            "packs": packs,
            "characters": character_list,
            "cores": cores,
            "recent_score": recent,
            "max_friend": MAX_FRIEND_COUNT,
            "rating": self.rating_ptt(),
            "join_date": self.join_date,
            "global_rank": global_rank,
            "country": "",
            "course_banners": course_banners,
            "world_mode_locked_end_ts": self.world_mode_locked_end_ts,
            "locked_char_ids": [],
            "user_missions": missions,
            "pick_ticket": pick_ticket,
            "custom_banner": self.custom_banner,
            "insight_state": self.insight_state,
            "has_email": !self.email.is_empty(),
            "is_profile_public": self.is_profile_public,
            "showcase_characters": self.showcase_characters,
        }))
    }
}

/// Python emits the int 0 (not 0.0) when a DB double column is falsy:
/// `x if x else 0` in UserInfo.from_list.
fn py_number(v: f64) -> Value {
    if v == 0.0 {
        serde_json::json!(0)
    } else {
        serde_json::json!(v)
    }
}

fn user_id_value(value: &Value) -> ArcResult<String> {
    Ok(match value {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => {
            if *b {
                "1".to_string()
            } else {
                "0".to_string()
            }
        }
        Value::Null => String::new(),
        _ => return Err(ArcError::input("invalid value")),
    })
}

/// Set stamina offset helper used by items (stamina6 etc.):
/// select_current_stamina, add offset, persist via update semantics.
pub async fn update_stamina_offset(conn: Conn<'_>, user_id: i64, offset: i64) -> ArcResult<()> {
    let row: Option<(Option<i64>, Option<i64>)> =
        sqlx::query_as("select max_stamina_ts, stamina from user where user_id = ?")
            .bind(user_id)
            .fetch_optional(&mut **conn)
            .await?;
    let (ts, stamina) = row.ok_or_else(|| ArcError::no_data("The user does not exist."))?;
    let mut s = Stamina::default();
    s.set_value(ts, stamina);
    let current = s.stamina();
    s.set_stamina_value((current + offset) as f64);
    sqlx::query("update user set max_stamina_ts=?, stamina=? where user_id=?")
        .bind(s.max_stamina_ts)
        .bind(s.stamina())
        .bind(user_id)
        .execute(&mut **conn)
        .await?;
    Ok(())
}

// ---------------- register ----------------

pub async fn set_register_name(conn: Conn<'_>, name: &str) -> ArcResult<String> {
    let len = name.chars().count();
    if !(3..=16).contains(&len) {
        return Err(ArcError::input("Username is invalid."));
    }
    let exists: (i64,) = sqlx::query_as("select exists(select * from user where name = ?)")
        .bind(name)
        .fetch_one(&mut **conn)
        .await?;
    if exists.0 == 0 {
        Ok(name.to_string())
    } else {
        Err(ArcError::data_exist("Username exists.")
            .with_code(101)
            .api(-210))
    }
}

pub fn set_register_password(password: &str) -> ArcResult<String> {
    let len = password.chars().count();
    if !(8..=32).contains(&len) {
        return Err(ArcError::input("Password is invalid."));
    }
    Ok(password.to_string())
}

pub async fn set_register_email(conn: Conn<'_>, email: &str) -> ArcResult<String> {
    let len = email.chars().count();
    if !(4..=64).contains(&len) || !email.contains('@') || !email.contains('.') {
        return Err(ArcError::input("Email address is invalid."));
    }
    let exists: (i64,) = sqlx::query_as("select exists(select * from user where email = ?)")
        .bind(email)
        .fetch_one(&mut **conn)
        .await?;
    if exists.0 == 0 {
        Ok(email.to_string())
    } else {
        Err(ArcError::data_exist("Email address exists.")
            .with_code(102)
            .api(-211))
    }
}

pub async fn build_user_code(conn: Conn<'_>) -> ArcResult<String> {
    for _ in 0..1000 {
        let code: String = (0..9)
            .map(|_| char::from(b'0' + (rand::random::<u8>() % 10)))
            .collect();
        let exists: (i64,) =
            sqlx::query_as("select exists(select * from user where user_code = ?)")
                .bind(&code)
                .fetch_one(&mut **conn)
                .await?;
        if exists.0 == 0 {
            return Ok(code);
        }
    }
    Err(ArcError::new("No available user code."))
}

pub async fn build_user_id(conn: Conn<'_>) -> ArcResult<i64> {
    let row: (Option<i64>,) = sqlx::query_as("select max(user_id) from user")
        .fetch_one(&mut **conn)
        .await?;
    Ok(match row.0 {
        Some(max) => max + 1,
        None => 2_000_001,
    })
}

async fn insert_user_char(conn: Conn<'_>, user_id: i64) -> ArcResult<()> {
    sqlx::query("insert into user_char values(?,?,?,?,?,?,0)")
        .bind(user_id)
        .bind(0)
        .bind(1)
        .bind(0)
        .bind(0)
        .bind(0)
        .execute(&mut **conn)
        .await?;
    sqlx::query("insert into user_char values(?,?,?,?,?,?,0)")
        .bind(user_id)
        .bind(1)
        .bind(1)
        .bind(0)
        .bind(0)
        .bind(0)
        .execute(&mut **conn)
        .await?;
    let rows: Vec<(i64, i64, i64)> =
        sqlx::query_as("select character_id, max_level, is_uncapped from characters")
            .fetch_all(&mut **conn)
            .await?;
    for (character_id, max_level, is_uncapped) in rows {
        let exp = if max_level == 30 { 25000 } else { 10000 };
        sqlx::query("replace into user_char_full values(?,?,?,?,?,?,0)")
            .bind(user_id)
            .bind(character_id)
            .bind(max_level)
            .bind(exp)
            .bind(is_uncapped)
            .bind(0)
            .execute(&mut **conn)
            .await?;
    }
    Ok(())
}

/// Full register (UserRegister.register). Returns user_id.
#[allow(clippy::too_many_arguments)]
pub async fn register(
    conn: Conn<'_>,
    name: &str,
    password: &str,
    email: &str,
    device_id: Option<&str>,
    ip: Option<&str>,
    is_allow_marketing_email: bool,
) -> ArcResult<i64> {
    if let Some(device) = device_id {
        if !register_device_limiter().hit(device) {
            return Err(ArcError::rate_limit(format!(
                "Too many register attempts of device `{device}`"
            ))
            .with_code(124)
            .api(-213));
        }
    }
    if let Some(ip) = ip {
        if ip != "127.0.0.1" && !register_ip_limiter().hit(ip) {
            return Err(
                ArcError::rate_limit(format!("Too many register attempts of ip `{ip}`"))
                    .with_code(124)
                    .api(-213),
            );
        }
    }
    let now = now_millis();
    let user_code = build_user_code(conn).await?;
    let user_id = build_user_id(conn).await?;
    insert_user_char(conn, user_id).await?;

    sqlx::query(
        "insert into user(user_id, name, password, join_date, user_code, rating_ptt,
        character_id, is_skill_sealed, is_char_uncapped, is_char_uncapped_override, is_hide_rating, favorite_character, max_stamina_notification_enabled, current_map, ticket, prog_boost, email, is_allow_marketing_email)
        values(?, ?, ?, ?, ?, 0, 0, 0, 0, 0, 0, -1, 0, '', ?, 0, ?, ?)",
    )
    .bind(user_id)
    .bind(name)
    .bind(hash_pwd(password))
    .bind(now.to_string())
    .bind(&user_code)
    .bind(config().default_memories)
    .bind(email)
    .bind(if is_allow_marketing_email { 1 } else { 0 })
    .execute(&mut **conn)
    .await?;
    Ok(user_id)
}

// ---------------- login ----------------

/// _arc_auto_ban: returns ban duration in ms.
async fn arc_auto_ban(conn: Conn<'_>, user_id: i64, now: i64) -> ArcResult<i64> {
    sqlx::query("delete from login where user_id=?")
        .bind(user_id)
        .execute(&mut **conn)
        .await?;
    let row: Option<(Option<String>,)> =
        sqlx::query_as("select ban_flag from user where user_id=?")
            .bind(user_id)
            .fetch_optional(&mut **conn)
            .await?;
    let ban_time = match row.and_then(|r| r.0) {
        Some(flag) if !flag.is_empty() => {
            let last_ban_time: i64 = flag
                .split(':')
                .next()
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
            let mut i = 0;
            while i < BAN_TIME.len() - 1 && BAN_TIME[i] <= last_ban_time {
                i += 1;
            }
            BAN_TIME[i]
        }
        _ => BAN_TIME[0],
    };
    let ban_flag = format!("{}:{}", ban_time, now + ban_time * 86_400_000);
    sqlx::query("update user set ban_flag=? where user_id=?")
        .bind(ban_flag)
        .bind(user_id)
        .execute(&mut **conn)
        .await?;
    Ok(ban_time * 86_400_000)
}

/// UserLogin._check_device
async fn check_device(
    conn: Conn<'_>,
    user_id: i64,
    device_id: &str,
    device_list: Vec<String>,
    now: i64,
) -> ArcResult<()> {
    let limit = config().login_device_number_limit;
    let mut should_delete_num = device_list.len() as i64 + 1 - limit;

    if !config().allow_login_same_device && device_list.iter().any(|d| d == device_id) {
        sqlx::query("delete from login where login_device=? and user_id=?")
            .bind(device_id)
            .bind(user_id)
            .execute(&mut **conn)
            .await?;
        let count = device_list
            .iter()
            .filter(|d| d.as_str() == device_id)
            .count() as i64;
        should_delete_num = device_list.len() as i64 + 1 - count - limit;
    }

    if should_delete_num >= 1 {
        if !config().allow_login_same_device && config().allow_ban_multidevice_user_auto {
            let row: (i64,) =
                sqlx::query_as("select count(*) from login where user_id=? and login_time>?")
                    .bind(user_id)
                    .bind(now - 86_400_000)
                    .fetch_one(&mut **conn)
                    .await?;
            if row.0 >= limit {
                let remaining_ts = arc_auto_ban(conn, user_id, now).await?;
                return Err(
                    ArcError::user_ban("Too many devices logging in during 24 hours.")
                        .with_code(105)
                        .extra(json!({"remaining_ts": remaining_ts})),
                );
            }
        }
        sqlx::query(
            "delete from login where id in (
                select id from (
                    select id from login where user_id=? order by id asc limit ?
                ) as oldest_login
            )",
        )
        .bind(user_id)
        .bind(should_delete_num)
        .execute(&mut **conn)
        .await?;
    }
    Ok(())
}

/// UserLogin.login -> (user_id, access token)
pub async fn login(
    conn: Conn<'_>,
    name: &str,
    password: &str,
    device_id: &str,
    ip: &str,
) -> ArcResult<(i64, String)> {
    if !game_login_limiter().hit(name) {
        return Err(
            ArcError::rate_limit(format!("Too many login attempts of username `{name}`"))
                .with_code(123)
                .api(-203),
        );
    }

    let row: Option<(i64, Option<String>, Option<String>)> =
        sqlx::query_as("select user_id, password, ban_flag from user where name = ?")
            .bind(name)
            .fetch_optional(&mut **conn)
            .await?;
    let (user_id, stored_password, ban_flag) = row.ok_or_else(|| {
        ArcError::no_data(format!("Username `{name}` does not exist.")).with_code(104)
    })?;

    let now = now_millis();
    if let Some(flag) = &ban_flag {
        if !flag.is_empty() {
            let ban_timestamp: i64 = flag
                .split(':')
                .nth(1)
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
            if ban_timestamp > now {
                let guard_msg = login_guard_ban_message(conn, user_id).await;
                let message = guard_msg.unwrap_or_else(|| {
                    format!("Too many devices user `{user_id}` logging in during 24 hours.")
                });
                return Err(ArcError::user_ban(message)
                    .with_code(105)
                    .extra(json!({"remaining_ts": ban_timestamp - now})));
            }
        }
    }

    let stored_password = stored_password.unwrap_or_default();
    if stored_password.is_empty() {
        return Err(
            ArcError::user_ban(format!("The account `{user_id}` has been banned.")).with_code(106),
        );
    }
    if stored_password != hash_pwd(password) {
        return Err(
            ArcError::no_access(format!("Wrong password of user `{user_id}`")).with_code(104),
        );
    }

    check_login_guard(conn, user_id, ip, device_id, now).await?;

    let mut token_input = format!("{user_id}{now}").into_bytes();
    token_input.extend_from_slice(&rand_bytes(8));
    let token = b64_encode(&sha256_digest(&token_input));

    let devices: Vec<(Option<String>,)> =
        sqlx::query_as("select login_device from login where user_id = ?")
            .bind(user_id)
            .fetch_all(&mut **conn)
            .await?;
    if !devices.is_empty() {
        let device_list: Vec<String> = devices
            .into_iter()
            .map(|r| r.0.unwrap_or_default())
            .collect();
        check_device(conn, user_id, device_id, device_list, now).await?;
    }

    sqlx::query(
        "insert into login(access_token, user_id, login_time, login_ip, login_device) values(?,?,?,?,?)",
    )
    .bind(&token)
    .bind(user_id)
    .bind(now)
    .bind(ip)
    .bind(device_id)
    .execute(&mut **conn)
    .await?;

    Ok((user_id, token))
}

/// UserAuth.token_get_id
pub async fn token_get_id(conn: Conn<'_>, token: &str) -> ArcResult<i64> {
    let row: Option<(i64,)> = sqlx::query_as("select user_id from login where access_token = ?")
        .bind(token)
        .fetch_optional(&mut **conn)
        .await?;
    row.map(|r| r.0)
        .ok_or_else(|| ArcError::no_access("Wrong token.").with_code(-4))
}

/// UserChanger.update_columns: update a set of user columns.
pub async fn update_columns(
    conn: Conn<'_>,
    user_id: i64,
    columns: &[(String, Value)],
) -> ArcResult<()> {
    if columns.is_empty() {
        return Ok(());
    }
    let sets = columns
        .iter()
        .map(|(c, _)| format!("{c}=?"))
        .collect::<Vec<_>>()
        .join(",");
    let sql = format!("update user set {sets} where user_id = ?");
    let mut q = sqlx::query(&sql);
    for (_, v) in columns {
        q = q.bind(user_id_value(v)?);
    }
    q.bind(user_id).execute(&mut **conn).await?;
    Ok(())
}

/// Select one plain column from user with default and int conversion.
pub async fn select_user_column_string(
    conn: Conn<'_>,
    user_id: i64,
    column: &str,
) -> ArcResult<Option<String>> {
    let __sql3 = format!("select {column} from user where user_id = ?");
    let row: Option<(Option<String>,)> = sqlx::query_as(&__sql3)
        .bind(user_id)
        .fetch_optional(&mut **conn)
        .await?;
    Ok(row.and_then(|r| r.0))
}

pub async fn select_user_column_int(
    conn: Conn<'_>,
    user_id: i64,
    column: &str,
    default: i64,
) -> ArcResult<i64> {
    let __sql4 = format!("select {column} from user where user_id = ?");
    let row: Option<(Option<i64>,)> = sqlx::query_as(&__sql4)
        .bind(user_id)
        .fetch_optional(&mut **conn)
        .await?;
    row.map(|r| r.0.unwrap_or(default))
        .ok_or_else(|| ArcError::no_data("No user.").api(-3))
}

// silence unused import
#[allow(dead_code)]
fn _touch() {
    let _ = parse_version;
    let _ = version_cmp;
}
