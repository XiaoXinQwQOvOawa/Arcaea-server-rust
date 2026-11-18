//! Scores, rating (PTT), recent30, ported from core/score.py.

use serde_json::{json, Map as JsonMap, Value};
use sqlx::{MySql, Transaction};

use crate::config::config;
use crate::db::query::SortSpec;
use crate::error::{ArcError, ArcResult};
use crate::util::{now_millis, now_secs};

use super::download::{get_song_file_md5, has_idx, score_table_for};
use super::item::Item;
use super::user::{FullUnlockFeature, UserInfo};

pub type Conn<'a> = &'a mut Transaction<'static, MySql>;

// weights come from config directly
fn best30_weight() -> f64 {
    config().best30_weight
}
fn recent10_weight() -> f64 {
    config().recent10_weight
}
fn best10_weight() -> f64 {
    config().best10_weight
}
fn best50_weight() -> f64 {
    config().best50_weight
}
fn clear_bonus() -> f64 {
    config().clear_bonus
}

#[derive(Debug, Clone, Default)]
pub struct Score {
    pub song: super::song::Chart,
    pub score: Option<i64>,
    pub shiny_perfect_count: Option<i64>,
    pub perfect_count: Option<i64>,
    pub near_count: Option<i64>,
    pub miss_count: Option<i64>,
    pub health: Option<i64>,
    pub modifier: Option<i64>,
    pub time_played: Option<i64>,
    pub best_clear_type: Option<i64>,
    pub clear_type: Option<i64>,
    pub rating: f64,
    pub score_v2: f64,
}

impl Score {
    pub fn set_score(
        &mut self,
        score: Option<i64>,
        shiny_perfect_count: Option<i64>,
        perfect_count: Option<i64>,
        near_count: Option<i64>,
        miss_count: Option<i64>,
        health: Option<i64>,
        modifier: Option<i64>,
        time_played: Option<i64>,
        clear_type: Option<i64>,
    ) {
        self.score = Some(score.unwrap_or(0));
        self.shiny_perfect_count = Some(shiny_perfect_count.unwrap_or(0));
        self.perfect_count = Some(perfect_count.unwrap_or(0));
        self.near_count = Some(near_count.unwrap_or(0));
        self.miss_count = Some(miss_count.unwrap_or(0));
        self.health = Some(health.unwrap_or(0));
        self.modifier = Some(modifier.unwrap_or(0));
        self.time_played = Some(time_played.unwrap_or(0));
        self.clear_type = Some(clear_type.unwrap_or(0));
    }

    pub fn get_song_grade(score: i64) -> i64 {
        if score >= 9_900_000 {
            6
        } else if score >= 9_800_000 {
            5
        } else if score >= 9_500_000 {
            4
        } else if score >= 9_200_000 {
            3
        } else if score >= 8_900_000 {
            2
        } else if score >= 8_600_000 {
            1
        } else {
            0
        }
    }

    pub fn song_grade(&self) -> i64 {
        Self::get_song_grade(self.score.unwrap_or(0))
    }

    pub fn get_song_state(clear_type: i64) -> i64 {
        match clear_type {
            3 => 5, // PM
            2 => 4, // FC
            5 => 3, // Hard
            1 => 2, // Clear
            4 => 1, // Easy
            _ => 0, // Track Lost
        }
    }

    pub fn song_state(&self) -> i64 {
        Self::get_song_state(self.clear_type.unwrap_or(0))
    }

    pub fn all_note_count(&self) -> i64 {
        self.perfect_count.unwrap_or(0)
            + self.near_count.unwrap_or(0)
            + self.miss_count.unwrap_or(0)
    }

    pub fn is_valid(&self) -> bool {
        self.get_invalid_reason(false).is_none()
    }

    /// Score.get_invalid_reason (the base version without hash checks).
    pub fn get_invalid_reason(&self, force: bool) -> Option<String> {
        if config().allow_all_score && !force {
            return None;
        }
        if self.shiny_perfect_count.is_none()
            || self.perfect_count.is_none()
            || self.near_count.is_none()
            || self.miss_count.is_none()
            || self.score.is_none()
            || self.time_played.is_none()
        {
            return Some("score data is incomplete".into());
        }
        let shiny = self.shiny_perfect_count.unwrap_or(0);
        let perfect = self.perfect_count.unwrap_or(0);
        let near = self.near_count.unwrap_or(0);
        let miss = self.miss_count.unwrap_or(0);
        let score = self.score.unwrap_or(0);
        let time_played = self.time_played.unwrap_or(0);
        if shiny < 0 || perfect < 0 || near < 0 || miss < 0 || score < 0 || time_played <= 0 {
            return Some("count, score or time played is negative".into());
        }
        if shiny > perfect {
            return Some(format!(
                "shiny perfect count `{shiny}` is larger than perfect count `{perfect}`"
            ));
        }
        let difficulty = self.song.difficulty.unwrap_or(-1);
        if !(0..=4).contains(&difficulty) {
            return Some(format!("difficulty `{difficulty}` is invalid"));
        }
        let all_note = self.all_note_count();
        if all_note == 0 {
            return Some("note count is zero".into());
        }
        let calc_score =
            10_000_000.0 / all_note as f64 * (perfect as f64 + near as f64 / 2.0) + shiny as f64;
        if (calc_score - score as f64).abs() >= 5.0 {
            return Some(format!(
                "score `{score}` does not match note counts, expected `{calc_score:.2}`"
            ));
        }
        None
    }

    pub fn calculate_rating(defnum: f64, score: i64, clear_type: i64) -> f64 {
        if defnum <= 0.0 {
            return -1.0;
        }
        let mut ptt = if score >= 10_000_000 {
            defnum + 2.0
        } else if score < 9_800_000 {
            (defnum + (score - 9_500_000) as f64 / 300_000.0).max(0.0)
        } else {
            defnum + 1.0 + (score as f64 - 9_800_000.0) / 200_000.0
        };
        if clear_type != 0 {
            ptt += clear_bonus();
        }
        ptt
    }

    pub fn calculate_score_v2(
        defnum: f64,
        shiny_perfect_count: i64,
        perfect_count: i64,
        near_count: i64,
        miss_count: i64,
    ) -> f64 {
        if defnum <= 0.0 {
            return 0.0;
        }
        let all_note = perfect_count + near_count + miss_count;
        if all_note == 0 {
            return 0.0;
        }
        let all_note_f = all_note as f64;
        let shiny_ratio = shiny_perfect_count as f64 / all_note_f;
        let score_ratio = (perfect_count as f64 + near_count as f64 / 2.0) / all_note_f
            + shiny_perfect_count as f64 / 10_000_000.0;
        let acc_rating = (shiny_ratio - 0.9).clamp(0.0, 0.095) / 9.5 * 25.0;
        let score_rating = (score_ratio - 0.99).clamp(0.0, 0.01) * 75.0;
        defnum * (acc_rating + score_rating)
    }

    /// Score.get_rating_by_calc
    pub async fn get_rating_by_calc(&mut self, conn: Conn<'_>) -> ArcResult<f64> {
        if self.song.defnum.is_none() || self.song.defnum == Some(0) {
            self.song.select(conn).await?;
        }
        let defnum = self.song.chart_const();
        self.rating = Self::calculate_rating(
            defnum,
            self.score.unwrap_or(0),
            self.clear_type.unwrap_or(0),
        );
        self.score_v2 = Self::calculate_score_v2(
            defnum,
            self.shiny_perfect_count.unwrap_or(0),
            self.perfect_count.unwrap_or(0),
            self.near_count.unwrap_or(0),
            self.miss_count.unwrap_or(0),
        );
        Ok(self.rating)
    }

    pub fn to_dict(&self) -> Value {
        let mut r = JsonMap::new();
        r.insert("rating".into(), json!(self.rating));
        r.insert("modifier".into(), json!(self.modifier));
        r.insert("time_played".into(), json!(self.time_played));
        r.insert("health".into(), json!(self.health));
        r.insert("clear_type".into(), json!(self.clear_type));
        r.insert("miss_count".into(), json!(self.miss_count));
        r.insert("near_count".into(), json!(self.near_count));
        r.insert("perfect_count".into(), json!(self.perfect_count));
        r.insert(
            "shiny_perfect_count".into(),
            json!(self.shiny_perfect_count),
        );
        r.insert("score".into(), json!(self.score));
        r.insert("difficulty".into(), json!(self.song.difficulty));
        r.insert("song_id".into(), json!(self.song.song_id));
        if let Some(name) = &self.song.song_name {
            if !name.is_empty() {
                r.insert("song_name".into(), json!(name));
            }
        }
        Value::Object(r)
    }
}

// ============================ UserScore ============================

#[derive(Debug, Clone)]
pub struct UserScore {
    pub score: Score,
    pub rank: Option<i64>,
}

impl UserScore {
    pub fn new() -> Self {
        Self {
            score: Score::default(),
            rank: None,
        }
    }

    /// UserScore.from_list on a best_score row.
    pub fn from_list(
        row: &(
            i64,
            String,
            i64,
            i64,
            i64,
            i64,
            i64,
            i64,
            i64,
            i64,
            i64,
            i64,
            i64,
            f64,
            f64,
        ),
    ) -> Self {
        let mut s = Score::default();
        s.song.song_id = Some(row.1.clone());
        s.song.difficulty = Some(row.2);
        s.set_score(
            Some(row.3),
            Some(row.4),
            Some(row.5),
            Some(row.6),
            Some(row.7),
            Some(row.8),
            Some(row.9),
            Some(row.10),
            Some(row.12),
        );
        s.best_clear_type = Some(row.11);
        s.rating = row.13;
        s.score_v2 = row.14;
        Self {
            score: s,
            rank: None,
        }
    }

    pub fn to_dict(&self, user: Option<&UserInfo>, has_user_info: bool) -> Value {
        let mut r = self.score.to_dict();
        r["best_clear_type"] = json!(self.score.best_clear_type);
        if has_user_info {
            if let Some(u) = user {
                r["user_id"] = json!(u.user_id);
                r["name"] = json!(u.name);
                r["is_skill_sealed"] = json!(u.is_skill_sealed);
                // character_displayed may need DB; approximate with stored char
                let char = u.favorite_character.clone().unwrap_or(u.character.clone());
                r["is_char_uncapped"] = json!(if char.is_uncapped_override {
                    false
                } else {
                    char.is_uncapped
                });
                r["character"] = json!(char.character_id);
            }
        }
        if let Some(rank) = self.rank {
            r["rank"] = json!(rank);
        }
        r
    }
}

// ============================ UserPlay ============================

#[derive(Debug, Clone, Default)]
pub struct UserPlay {
    pub score: Score,
    pub user_id: i64,
    pub song_token: Option<String>,
    pub song_hash: Option<String>,
    pub submission_hash: Option<String>,
    pub beyond_gauge: i64,
    pub unrank_flag: bool,
    pub new_best_protect_flag: bool,
    pub ptt_value: Option<f64>,

    pub is_world_mode: Option<bool>,
    pub stamina_multiply: i64,
    pub fragment_multiply: i64,
    pub prog_boost_multiply: i64,
    pub beyond_boost_gauge_usage: i64,

    pub course_play_state: Option<i64>,
    pub course_play: Option<super::course::CoursePlay>,

    pub combo_interval_bonus: Option<i64>,
    pub hp_interval_bonus: Option<i64>,
    pub fever_bonus: Option<i64>,
    pub rank_bonus: Option<i64>,
    pub maya_gauge: Option<i64>,
    pub nextstage_bonus: Option<i64>,
    pub skill_cytusii_flag: Option<String>,
    pub skill_chinatsu_flag: Option<String>,
    pub highest_health: Option<i64>,
    pub lowest_health: Option<i64>,

    pub room_code: Option<String>,
    pub room_total_score: Option<i64>,
    pub room_total_players: Option<i64>,

    pub invasion_flag: Option<i64>,

    pub world_play: Option<super::world::WorldPlay>,
}

impl UserPlay {
    pub fn new(user_id: i64) -> Self {
        Self {
            user_id,
            stamina_multiply: 1,
            fragment_multiply: 100,
            ..Default::default()
        }
    }

    pub fn is_protected(&self) -> bool {
        self.score.health == Some(-1)
            || self.score.score.unwrap_or(0) >= 9_800_000
            || self.new_best_protect_flag
    }

    /// UserPlay.get_invalid_reason with hash verification.
    pub fn get_invalid_reason(&self, force: bool) -> Option<String> {
        // `allow_all_score` means "accept everything": when it is enabled the
        // caller passes `force = false` and only logs the reason returned by
        // `force = true`. Without this early return the chart-hash and
        // submission-hash checks below would still reject every upload.
        if config().allow_all_score && !force {
            return None;
        }
        let base = self.score.get_invalid_reason(force);
        if base.is_some() {
            return base;
        }

        // chart md5 check (skip when server has no chart file)
        let song_id = self.score.song.song_id.clone().unwrap_or_default();
        let difficulty = self.score.song.difficulty.unwrap_or(0);
        if let Some(songfile_hash) = get_song_file_md5(&song_id, &format!("{difficulty}.aff")) {
            if Some(&songfile_hash) != self.song_hash.as_ref() {
                return Some(format!(
                    "chart hash mismatch, client `{}`, server `{songfile_hash}`",
                    self.song_hash.clone().unwrap_or_default()
                ));
            }
        }

        let mut x = format!(
            "{}{}{}{}{}{}{}{}{}{}{}{}",
            self.song_token.clone().unwrap_or_default(),
            self.song_hash.clone().unwrap_or_default(),
            song_id,
            difficulty,
            self.score.score.unwrap_or(0),
            self.score.shiny_perfect_count.unwrap_or(0),
            self.score.perfect_count.unwrap_or(0),
            self.score.near_count.unwrap_or(0),
            self.score.miss_count.unwrap_or(0),
            self.score.health.unwrap_or(0),
            self.score.modifier.unwrap_or(0),
            self.score.clear_type.unwrap_or(0),
        );

        if let Some(bonus) = self.combo_interval_bonus {
            if bonus < 0 || bonus as f64 > self.score.all_note_count() as f64 / 150.0 {
                return Some(format!("combo interval bonus `{bonus}` is out of range"));
            }
            x.push_str(&bonus.to_string());
        }
        if let Some(bonus) = self.hp_interval_bonus {
            if bonus < 0 {
                return Some(format!("hp interval bonus `{bonus}` is negative"));
            }
        }
        if let Some(bonus) = self.fever_bonus {
            if bonus < 0 || bonus > self.score.perfect_count.unwrap_or(0) * 5 {
                return Some(format!("fever bonus `{bonus}` is out of range"));
            }
        }
        if let Some(bonus) = self.rank_bonus {
            if !(0..=4).contains(&bonus) {
                return Some(format!("rank bonus `{bonus}` is out of range"));
            }
        }

        let y = format!(
            "{}{}",
            self.user_id,
            self.song_hash.clone().unwrap_or_default()
        );
        let checksum = crate::util::md5_str(&(x + &crate::util::md5_str(&y)));
        if Some(&checksum) != self.submission_hash.as_ref() {
            return Some(format!(
                "submission hash mismatch, server `{checksum}`, client `{}`",
                self.submission_hash.clone().unwrap_or_default()
            ));
        }
        None
    }

    /// UserPlay.get_play_state (from songplay_token).
    pub async fn get_play_state(&mut self, conn: Conn<'_>, user: &mut UserInfo) -> ArcResult<()> {
        let token = self.song_token.clone().unwrap_or_default();
        if token == "1145141919810" {
            self.is_world_mode = Some(false);
            self.course_play_state = Some(-1);
            return Ok(());
        }
        let row: Option<(
            String,         // 0 token
            i64,            // 1 user_id
            Option<String>, // 2 song_id
            Option<i64>,    // 3 difficulty
            Option<String>, // 4 course_id
            Option<i64>,    // 5 course_state
            Option<i64>,    // 6 course_score
            Option<i64>,    // 7 course_clear_type
            Option<i64>,    // 8 stamina_multiply
            Option<i64>,    // 9 fragment_multiply
            Option<i64>,    // 10 prog_boost_multiply
            Option<i64>,    // 11 beyond_boost_gauge_usage
            Option<String>, // 12 skill_cytusii_flag
            Option<String>, // 13 skill_chinatsu_flag
            Option<i64>,    // 14 invasion_flag
        )> = sqlx::query_as("select * from songplay_token where token=?")
            .bind(&token)
            .fetch_optional(&mut **conn)
            .await?;

        let Some(x) = row else {
            self.is_world_mode = Some(false);
            self.course_play_state = Some(-1);
            return Ok(());
        };

        let course_id_opt = x.4.clone().filter(|s| !s.is_empty());
        if let Some(course_id) = course_id_opt {
            let mut course = super::course::CoursePlay::new(user.user_id, course_id.clone());
            course.course_id = course_id;
            course.score = x.6.unwrap_or(0);
            course.clear_type = x.7.unwrap_or(3);
            self.course_play = Some(course);
            self.is_world_mode = Some(false);
            self.course_play_state = Some(x.5.unwrap_or(0));
        } else {
            self.stamina_multiply = x.8.unwrap_or(1);
            self.fragment_multiply = x.9.unwrap_or(100);
            self.prog_boost_multiply = x.10.unwrap_or(0);
            self.beyond_boost_gauge_usage = x.11.unwrap_or(0);
            self.skill_cytusii_flag = x.12.filter(|s| !s.is_empty());
            self.skill_chinatsu_flag = x.13.filter(|s| !s.is_empty());
            self.invasion_flag = x.14;
            self.is_world_mode = Some(true);
            self.course_play_state = Some(-1);
        }
        Ok(())
    }

    /// UserPlay.set_play_state_for_world
    #[allow(clippy::too_many_arguments)]
    pub async fn set_play_state_for_world(
        &mut self,
        conn: Conn<'_>,
        user: &mut UserInfo,
        stamina_multiply: i64,
        fragment_multiply: i64,
        prog_boost_multiply: i64,
        beyond_boost_gauge_usage: i64,
        skill_cytusii_flag: Option<String>,
        skill_chinatsu_flag: Option<String>,
    ) -> ArcResult<()> {
        self.song_token = Some(crate::util::b64_encode(&crate::util::rand_bytes(64)));
        self.stamina_multiply = stamina_multiply;
        self.fragment_multiply = fragment_multiply;
        self.prog_boost_multiply = prog_boost_multiply;
        self.beyond_boost_gauge_usage = beyond_boost_gauge_usage;
        self.skill_cytusii_flag = skill_cytusii_flag;
        self.skill_chinatsu_flag = skill_chinatsu_flag;

        if self.prog_boost_multiply != 0 || self.beyond_boost_gauge_usage != 0 {
            let row: Option<(Option<i64>, Option<f64>)> =
                sqlx::query_as("select prog_boost, beyond_boost_gauge from user where user_id=?")
                    .bind(user.user_id)
                    .fetch_optional(&mut **conn)
                    .await?;
            if let Some((prog_boost, gauge)) = row {
                self.prog_boost_multiply = if prog_boost.unwrap_or(0) == 300 {
                    300
                } else {
                    0
                };
                let gauge = gauge.unwrap_or(0.0);
                if gauge < self.beyond_boost_gauge_usage as f64
                    || !(self.beyond_boost_gauge_usage == 100
                        || self.beyond_boost_gauge_usage == 200)
                {
                    self.beyond_boost_gauge_usage = 0;
                }
            }
        }

        user.select_user_about_current_map(conn).await?;
        user.current_map.map.select_map_info()?;
        user.select_user_about_stamina(conn).await?;
        let cost = user.current_map.map.stamina_cost.unwrap_or(0) * self.stamina_multiply;
        if user.stamina.stamina() < cost {
            return Err(ArcError::stamina_not_enough("Stamina is not enough."));
        }

        let mut fatalis_stamina_multiply = 1i64;
        user.select_user_about_character(conn).await?;
        let chars = user.characters_list(conn).await?;
        user.ensure_character_owned(conn, &chars).await?;
        if !user.is_skill_sealed {
            let full =
                super::user::user_full_unlock(conn, user.user_id, FullUnlockFeature::Character)
                    .await;
            user.character
                .select_character_info(conn, user.user_id, full)
                .await?;
            let start_w =
                (1.0 - config().invasion_start_weight - config().invasion_hard_weight).max(0.0);
            let hard_w = config().invasion_hard_weight.max(0.0);
            let start_skill = config().invasion_start_weight.max(0.0);
            let flag = weighted_choice(&[0, 1, 2], &[start_w, start_skill, hard_w]);
            if user.is_insight_enabled(conn).await? && flag != 0 {
                self.invasion_flag = Some(flag);
            } else if user.character.skill_id_displayed().as_deref() == Some("skill_fatalis") {
                fatalis_stamina_multiply = 2;
            }
        }

        self.clear_play_state(conn, user.user_id).await?;
        sqlx::query("insert into songplay_token values(?,?,?,?,'',-1,0,0,?,?,?,?,?,?,?)")
            .bind(self.song_token.clone().unwrap_or_default())
            .bind(user.user_id)
            .bind(self.score.song.song_id.clone().unwrap_or_default())
            .bind(self.score.song.difficulty.unwrap_or(0))
            .bind(self.stamina_multiply)
            .bind(self.fragment_multiply)
            .bind(self.prog_boost_multiply)
            .bind(self.beyond_boost_gauge_usage)
            .bind(self.skill_cytusii_flag.clone())
            .bind(self.skill_chinatsu_flag.clone())
            .bind(self.invasion_flag)
            .execute(&mut **conn)
            .await?;

        let cost_total = cost * fatalis_stamina_multiply;
        let current = user.stamina.stamina();
        user.stamina
            .set_stamina_value((current - cost_total) as f64);
        persist_stamina(conn, user).await?;
        Ok(())
    }

    /// UserPlay.set_play_state_for_course
    pub async fn set_play_state_for_course(
        &mut self,
        conn: Conn<'_>,
        user: &mut UserInfo,
        use_course_skip_purchase: bool,
        course_id: Option<String>,
    ) -> ArcResult<()> {
        self.song_token = Some(format!(
            "c_{}",
            crate::util::b64_encode(&crate::util::rand_bytes(64))
        ));
        if let Some(id) = course_id {
            if let Some(course) = &mut self.course_play {
                course.course_id = id;
            }
        }

        self.course_play_state = Some(0);
        if let Some(course) = &mut self.course_play {
            course.score = 0;
            course.clear_type = 3;
        }

        let (course_id_str, state, score, clear_type) = match &self.course_play {
            Some(c) => (c.course_id.clone(), 0, c.score, c.clear_type),
            None => (String::new(), 0, 0, 3),
        };

        sqlx::query("insert into songplay_token values(?,?,?,?,?,?,?,?,1,100,0,0,\"\",\"\",0)")
            .bind(self.song_token.clone().unwrap_or_default())
            .bind(user.user_id)
            .bind(self.score.song.song_id.clone().unwrap_or_default())
            .bind(self.score.song.difficulty.unwrap_or(0))
            .bind(course_id_str)
            .bind(state)
            .bind(score)
            .bind(clear_type)
            .execute(&mut **conn)
            .await?;

        user.select_user_about_stamina(conn).await?;
        if use_course_skip_purchase {
            let core = Item {
                item_type: super::item::ItemType::Core,
                item_id: "core_course_skip_purchase".into(),
                amount: -1,
                is_available: true,
            };
            core.user_claim(conn, user.user_id).await?;
        } else {
            if user.stamina.stamina() < crate::constant::COURSE_STAMINA_COST {
                return Err(ArcError::stamina_not_enough("Stamina is not enough."));
            }
            let current = user.stamina.stamina();
            user.stamina
                .set_stamina_value((current - crate::constant::COURSE_STAMINA_COST) as f64);
            persist_stamina(conn, user).await?;
        }
        Ok(())
    }

    /// UserPlay.update_token_for_course
    pub async fn update_token_for_course(
        &mut self,
        conn: Conn<'_>,
        user: &mut UserInfo,
    ) -> ArcResult<()> {
        let previous = self.song_token.clone().unwrap_or_default();
        self.song_token = Some(format!(
            "c_{}",
            crate::util::b64_encode(&crate::util::rand_bytes(64))
        ));
        sqlx::query("update songplay_token set token=? where token=?")
            .bind(self.song_token.clone().unwrap_or_default())
            .bind(previous)
            .execute(&mut **conn)
            .await?;
        user.select_user_about_stamina(conn).await?;
        Ok(())
    }

    /// UserPlay.update_play_state_for_course
    pub async fn update_play_state_for_course(&self, conn: Conn<'_>) -> ArcResult<()> {
        let (state, score, clear_type) = match &self.course_play {
            Some(c) => (self.course_play_state.unwrap_or(0), c.score, c.clear_type),
            None => (self.course_play_state.unwrap_or(0), 0, 3),
        };
        sqlx::query(
            "update songplay_token set course_state=?, course_score=?, course_clear_type=? where token=?",
        )
        .bind(state)
        .bind(score)
        .bind(clear_type)
        .bind(self.song_token.clone().unwrap_or_default())
        .execute(&mut **conn)
        .await?;
        Ok(())
    }

    /// UserPlay.clear_play_state
    pub async fn clear_play_state(&self, conn: Conn<'_>, user_id: i64) -> ArcResult<()> {
        sqlx::query("delete from songplay_token where user_id=?")
            .bind(user_id)
            .execute(&mut **conn)
            .await?;
        Ok(())
    }

    /// UserPlay.record_score: async log write.
    pub fn record_score(&self) {
        let table = score_table_for(&self.score.song.song_id.clone().unwrap_or_default())
            .replace("best_score", "log_user_score");
        let table = if table == "log_user_score" {
            table
        } else {
            "log_unindexed_score".to_string()
        };
        let user_id = self.user_id;
        let song_id = self.score.song.song_id.clone().unwrap_or_default();
        let difficulty = self.score.song.difficulty.unwrap_or(0);
        let time_played = self.score.time_played.unwrap_or(0);
        let score = self.score.score.unwrap_or(0);
        let shiny = self.score.shiny_perfect_count.unwrap_or(0);
        let perfect = self.score.perfect_count.unwrap_or(0);
        let near = self.score.near_count.unwrap_or(0);
        let miss = self.score.miss_count.unwrap_or(0);
        let health = self.score.health.unwrap_or(0);
        let modifier = self.score.modifier.unwrap_or(0);
        let clear_type = self.score.clear_type.unwrap_or(0);
        let rating = self.score.rating;
        crate::bgtask::spawn_bg(async move {
            let pool = crate::state::db_pool();
            if let Ok(mut tx) = pool.begin().await {
                let __sql1 =
                    format!("insert ignore into {table} values(?,?,?,?,?,?,?,?,?,?,?,?,?)");
                let _ = sqlx::query(&__sql1)
                    .bind(user_id)
                    .bind(song_id)
                    .bind(difficulty)
                    .bind(time_played)
                    .bind(score)
                    .bind(shiny)
                    .bind(perfect)
                    .bind(near)
                    .bind(miss)
                    .bind(health)
                    .bind(modifier)
                    .bind(clear_type)
                    .bind(rating)
                    .execute(&mut *tx)
                    .await;
                let _ = tx.commit().await;
            }
        });
    }

    /// UserPlay.record_rating_ptt (once per day)
    pub fn record_rating_ptt(&self, user_rating_ptt: f64) {
        let user_id = self.user_id;
        let today = crate::util::get_today_timestamp();
        crate::bgtask::spawn_bg(async move {
            let pool = crate::state::db_pool();
            if let Ok(mut tx) = pool.begin().await {
                let row: Option<(f64,)> = sqlx::query_as(
                    "select rating_ptt from log_user_rating where user_id=? and time=?",
                )
                .bind(user_id)
                .bind(today)
                .fetch_optional(&mut *tx)
                .await
                .unwrap_or(None);
                let old = row.map(|r| r.0).unwrap_or(0.0);
                if old != user_rating_ptt {
                    let _ = sqlx::query("replace into log_user_rating values(?,?,?)")
                        .bind(user_id)
                        .bind(today)
                        .bind(user_rating_ptt)
                        .execute(&mut *tx)
                        .await;
                }
                let _ = tx.commit().await;
            }
        });
    }

    /// UserPlay.record_rating_ptt_history
    pub fn record_rating_ptt_history(&self, user_rating_ptt: f64) {
        let user_id = self.user_id;
        crate::bgtask::spawn_bg(async move {
            let pool = crate::state::db_pool();
            if let Ok(mut tx) = pool.begin().await {
                let row: Option<(f64,)> = sqlx::query_as(
                    "select rating_ptt from log_user_rating_history where user_id=? order by id desc limit 1",
                )
                .bind(user_id)
                .fetch_optional(&mut *tx)
                .await
                .unwrap_or(None);
                if row.map(|r| r.0) != Some(user_rating_ptt) {
                    let _ = sqlx::query(
                        "insert into log_user_rating_history(user_id, time, rating_ptt) values(?,?,?)",
                    )
                    .bind(user_id)
                    .bind(now_millis())
                    .bind(user_rating_ptt)
                    .execute(&mut *tx)
                    .await;
                }
                let _ = tx.commit().await;
            }
        });
    }

    /// UserPlay.upload_score — the main score submission pipeline.
    pub async fn upload_score(&mut self, conn: Conn<'_>, user: &mut UserInfo) -> ArcResult<()> {
        let song_id = self.score.song.song_id.clone().unwrap_or_default();
        let indexed_song = has_idx(&song_id);
        self.get_play_state(conn, user).await?;
        self.score.get_rating_by_calc(conn).await?;

        if !indexed_song {
            self.score.rating = 0.0;
            self.score.score_v2 = 0.0;
            self.unrank_flag = true;
        } else if self.score.rating < 0.0 {
            self.unrank_flag = true;
            self.score.rating = 0.0;
        } else {
            self.unrank_flag = false;
        }

        self.score.time_played = Some(now_secs());

        self.record_score();

        // update user recent columns
        sqlx::query(
            "update user set song_id = ?, difficulty = ?, score = ?, shiny_perfect_count = ?, perfect_count = ?, near_count = ?, miss_count = ?, health = ?, modifier = ?, clear_type = ?, rating = ?, time_played = ? where user_id = ?",
        )
        .bind(song_id.clone())
        .bind(self.score.song.difficulty.unwrap_or(0))
        .bind(self.score.score.unwrap_or(0))
        .bind(self.score.shiny_perfect_count.unwrap_or(0))
        .bind(self.score.perfect_count.unwrap_or(0))
        .bind(self.score.near_count.unwrap_or(0))
        .bind(self.score.miss_count.unwrap_or(0))
        .bind(self.score.health.unwrap_or(0))
        .bind(self.score.modifier.unwrap_or(0))
        .bind(self.score.clear_type.unwrap_or(0))
        .bind(self.score.rating)
        .bind(self.score.time_played.unwrap_or(0) * 1000)
        .bind(user.user_id)
        .execute(&mut **conn)
        .await?;

        let best_table = if indexed_song {
            "best_score"
        } else {
            "unindexed_best_score"
        };
        let __sql2 = format!(
            "select score, best_clear_type from {best_table} where user_id = ? and song_id = ? and difficulty = ?"
        );
        let row: Option<(i64, i64)> = sqlx::query_as(&__sql2)
            .bind(user.user_id)
            .bind(&song_id)
            .bind(self.score.song.difficulty.unwrap_or(0))
            .fetch_optional(&mut **conn)
            .await?;

        match row {
            None => {
                self.new_best_protect_flag = true;
                let __sql3 = format!(
                    "insert into {best_table} values(?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"
                );
                sqlx::query(&__sql3)
                    .bind(user.user_id)
                    .bind(&song_id)
                    .bind(self.score.song.difficulty.unwrap_or(0))
                    .bind(self.score.score.unwrap_or(0))
                    .bind(self.score.shiny_perfect_count.unwrap_or(0))
                    .bind(self.score.perfect_count.unwrap_or(0))
                    .bind(self.score.near_count.unwrap_or(0))
                    .bind(self.score.miss_count.unwrap_or(0))
                    .bind(self.score.health.unwrap_or(0))
                    .bind(self.score.modifier.unwrap_or(0))
                    .bind(self.score.time_played.unwrap_or(0))
                    .bind(self.score.clear_type.unwrap_or(0))
                    .bind(self.score.clear_type.unwrap_or(0))
                    .bind(self.score.rating)
                    .bind(self.score.score_v2)
                    .execute(&mut **conn)
                    .await?;
                if indexed_song {
                    user.update_global_rank(conn).await?;
                }
            }
            Some((old_score, old_best_clear_type)) => {
                self.new_best_protect_flag = false;
                if self.score.song_state() > Score::get_song_state(old_best_clear_type) {
                    let __sql4 = format!(
                        "update {best_table} set best_clear_type = ? where user_id = ? and song_id = ? and difficulty = ?"
                    );
                    sqlx::query(&__sql4)
                        .bind(self.score.clear_type.unwrap_or(0))
                        .bind(user.user_id)
                        .bind(&song_id)
                        .bind(self.score.song.difficulty.unwrap_or(0))
                        .execute(&mut **conn)
                        .await?;
                }
                if self.score.score.unwrap_or(0) >= old_score {
                    self.new_best_protect_flag = true;
                    let __sql5 = format!(
                        "update {best_table} set score = ?, shiny_perfect_count = ?, perfect_count = ?, near_count = ?, miss_count = ?, health = ?, modifier = ?, clear_type = ?, rating = ?, time_played = ?, score_v2 = ? where user_id = ? and song_id = ? and difficulty = ?"
                    );
                    sqlx::query(&__sql5)
                        .bind(self.score.score.unwrap_or(0))
                        .bind(self.score.shiny_perfect_count.unwrap_or(0))
                        .bind(self.score.perfect_count.unwrap_or(0))
                        .bind(self.score.near_count.unwrap_or(0))
                        .bind(self.score.miss_count.unwrap_or(0))
                        .bind(self.score.health.unwrap_or(0))
                        .bind(self.score.modifier.unwrap_or(0))
                        .bind(self.score.clear_type.unwrap_or(0))
                        .bind(self.score.rating)
                        .bind(self.score.time_played.unwrap_or(0))
                        .bind(self.score.score_v2)
                        .bind(user.user_id)
                        .bind(&song_id)
                        .bind(self.score.song.difficulty.unwrap_or(0))
                        .execute(&mut **conn)
                        .await?;
                    if indexed_song {
                        user.update_global_rank(conn).await?;
                    }
                }
            }
        }

        let mut ptt = Potential::new(user.user_id);
        if !self.unrank_flag {
            ptt.r30_push_score(conn, self).await?;
        }

        let user_rating_ptt = ptt.value(conn).await?;
        self.ptt_value = Some(user_rating_ptt);
        user.rating_ptt_real = user_rating_ptt;
        self.record_rating_ptt(user_rating_ptt);
        self.record_rating_ptt_history(user_rating_ptt);
        sqlx::query("update user set rating_ptt = ? where user_id = ?")
            .bind(user.rating_ptt_real)
            .bind(user.user_id)
            .execute(&mut **conn)
            .await?;

        // world mode
        if self.is_world_mode == Some(true) {
            user.select_user_about_world_play(conn).await?;
            user.current_map.map.select_map_info()?;
            let kind = if user.current_map.map.is_breached {
                super::world::WorldKind::Breached
            } else if user.current_map.map.is_beyond {
                super::world::WorldKind::Beyond
            } else {
                super::world::WorldKind::World
            };
            let mut world_play = super::world::WorldPlay::new(kind);
            world_play.update(conn, user, self).await?;
            self.world_play = Some(world_play);
        }

        // course mode
        if self.course_play_state.unwrap_or(-1) >= 0 {
            if let Some(mut course) = self.course_play.take() {
                course.update(conn, user, self).await?;
                self.course_play = Some(course);
            }
        }

        Ok(())
    }

    /// UserPlay.to_dict (world / course score response).
    pub async fn to_dict(&self, conn: Conn<'_>, user: &mut UserInfo) -> ArcResult<Value> {
        let (Some(is_world_mode), Some(course_state)) =
            (self.is_world_mode, self.course_play_state)
        else {
            return Ok(json!({}));
        };

        let mut r = if course_state == 4 {
            match &self.course_play {
                Some(c) => {
                    let banners = user.course_banners(conn).await?;
                    c.to_dict(user, &banners)
                }
                None => json!({}),
            }
        } else if is_world_mode {
            match &self.world_play {
                Some(w) => w.to_dict(user, self),
                None => json!({}),
            }
        } else {
            json!({})
        };

        r["user_rating"] = json!(user.rating_ptt());
        r["finale_challenge_higher"] = json!(self.score.rating > self.ptt_value.unwrap_or(0.0));
        r["global_rank"] = json!(user.global_rank(conn).await?);
        r["finale_play_value"] = json!(9.065 * self.score.rating.max(0.0).sqrt());
        Ok(r)
    }
}

fn weighted_choice(items: &[i64], weights: &[f64]) -> i64 {
    let total: f64 = weights.iter().sum();
    if total <= 0.0 {
        return items[0];
    }
    let mut r: f64 = rand::random::<f64>() * total;
    for (i, w) in weights.iter().enumerate() {
        r -= w;
        if r <= 0.0 {
            return items[i];
        }
    }
    items[items.len() - 1]
}

async fn persist_stamina(conn: Conn<'_>, user: &mut UserInfo) -> ArcResult<()> {
    sqlx::query("update user set max_stamina_ts=?, stamina=? where user_id=?")
        .bind(user.stamina.max_stamina_ts)
        .bind(user.stamina.stamina())
        .bind(user.user_id)
        .execute(&mut **conn)
        .await?;
    Ok(())
}

// ============================ Potential ============================

#[derive(Debug, Clone)]
pub struct Potential {
    pub user_id: i64,
    r30_tuples: Option<Vec<(i64, String, i64, f64)>>, // (r_index, song_id, difficulty, rating)
    pub r30: Option<Vec<Score>>,
}

impl Potential {
    pub fn new(user_id: i64) -> Self {
        Self {
            user_id,
            r30_tuples: None,
            r30: None,
        }
    }

    /// Potential.value
    pub async fn value(&mut self, conn: Conn<'_>) -> ArcResult<f64> {
        Ok(best30_weight() * self.get_best_n(conn, 30).await?
            + recent10_weight() * self.recent_10(conn).await?
            + best10_weight() * self.get_best_n(conn, 10).await?
            + best50_weight() * self.get_best_n(conn, 50).await?)
    }

    async fn get_best_n(&self, conn: Conn<'_>, n: i64) -> ArcResult<f64> {
        let row: Option<(Option<f64>,)> = sqlx::query_as(
            "select sum(rating) from (
                select rating from best_score where user_id = ? order by rating DESC limit ?
            ) as top_scores",
        )
        .bind(self.user_id)
        .bind(n)
        .fetch_optional(&mut **conn)
        .await?;
        Ok(row.and_then(|r| r.0).unwrap_or(0.0))
    }

    pub async fn select_recent_30_tuple(&mut self, conn: Conn<'_>) -> ArcResult<()> {
        let rows: Vec<(i64, String, i64, Option<f64>)> = sqlx::query_as(
            "select r_index, song_id, difficulty, rating from recent30 where user_id = ? and song_id != '' order by time_played DESC",
        )
        .bind(self.user_id)
        .fetch_all(&mut **conn)
        .await?;
        self.r30_tuples = Some(
            rows.into_iter()
                .map(|(idx, song, diff, rating)| (idx, song, diff, rating.unwrap_or(0.0)))
                .collect(),
        );
        Ok(())
    }

    pub async fn select_recent_30(&mut self, conn: Conn<'_>) -> ArcResult<()> {
        let rows: Vec<(String, i64, i64, i64, i64, i64, i64, i64, i64, i64, i64, f64)> =
            sqlx::query_as(
                "select song_id, difficulty, score, shiny_perfect_count, perfect_count, near_count, miss_count, health, modifier, time_played, clear_type, rating from recent30 where user_id = ? and song_id != '' order by time_played DESC",
            )
            .bind(self.user_id)
            .fetch_all(&mut **conn)
            .await?;
        let mut r30 = Vec::new();
        for x in rows {
            let mut s = Score::default();
            s.song.song_id = Some(x.0);
            s.song.difficulty = Some(x.1);
            s.set_score(
                Some(x.2),
                Some(x.3),
                Some(x.4),
                Some(x.5),
                Some(x.6),
                Some(x.7),
                Some(x.8),
                Some(x.9),
                Some(x.10),
            );
            s.rating = x.11;
            r30.push(s);
        }
        self.r30 = Some(r30);
        Ok(())
    }

    pub async fn recent_10(&mut self, conn: Conn<'_>) -> ArcResult<f64> {
        if self.r30_tuples.is_none() {
            self.select_recent_30_tuple(conn).await?;
        }
        let tuples = self.r30_tuples.clone().unwrap_or_default();
        let mut max_dict: std::collections::HashMap<(String, i64), f64> =
            std::collections::HashMap::new();
        for (_, song_id, difficulty, rating) in tuples {
            let key = (song_id, difficulty);
            let e = max_dict.entry(key).or_insert(rating);
            if *e < rating {
                *e = rating;
            }
        }
        let mut top: Vec<f64> = max_dict.into_values().collect();
        top.sort_by(|a, b| b.partial_cmp(a).unwrap_or(std::cmp::Ordering::Equal));
        Ok(top.into_iter().take(10).sum())
    }

    pub async fn recent_30_to_dict_list(&mut self, conn: Conn<'_>) -> ArcResult<Vec<Value>> {
        if self.r30.is_none() {
            self.select_recent_30(conn).await?;
        }
        Ok(self
            .r30
            .clone()
            .unwrap_or_default()
            .iter()
            .map(|s| s.to_dict())
            .collect())
    }

    async fn update_one_r30(
        &mut self,
        conn: Conn<'_>,
        r_index: i64,
        score: &UserPlay,
    ) -> ArcResult<()> {
        sqlx::query("replace into recent30 values(?,?,?,?,?,?,?,?,?,?,?,?,?,?)")
            .bind(self.user_id)
            .bind(r_index)
            .bind(score.score.time_played.unwrap_or(0))
            .bind(score.score.song.song_id.clone().unwrap_or_default())
            .bind(score.score.song.difficulty.unwrap_or(0))
            .bind(score.score.score.unwrap_or(0))
            .bind(score.score.shiny_perfect_count.unwrap_or(0))
            .bind(score.score.perfect_count.unwrap_or(0))
            .bind(score.score.near_count.unwrap_or(0))
            .bind(score.score.miss_count.unwrap_or(0))
            .bind(score.score.health.unwrap_or(0))
            .bind(score.score.modifier.unwrap_or(0))
            .bind(score.score.clear_type.unwrap_or(0))
            .bind(score.score.rating)
            .execute(&mut **conn)
            .await?;

        let tuples = self.r30_tuples.get_or_insert_with(Vec::new);
        let entry = (
            r_index,
            score.score.song.song_id.clone().unwrap_or_default(),
            score.score.song.difficulty.unwrap_or(0),
            score.score.rating,
        );
        if tuples.len() < 30 {
            tuples.push(entry);
            return Ok(());
        }
        for t in tuples.iter_mut() {
            if t.0 == r_index {
                *t = entry;
                break;
            }
        }
        Ok(())
    }

    /// Potential.r30_push_score (the classic recent30 selection algorithm).
    pub async fn r30_push_score(&mut self, conn: Conn<'_>, score: &UserPlay) -> ArcResult<()> {
        if self.r30_tuples.is_none() {
            self.select_recent_30_tuple(conn).await?;
        }
        let tuples = self.r30_tuples.clone().unwrap_or_default();

        if tuples.len() < 30 {
            return self.update_one_r30(conn, tuples.len() as i64, score).await;
        }

        let mut f_tuples: Vec<(i64, String, i64, f64)> = Vec::new();
        if score.is_protected() {
            f_tuples = tuples
                .iter()
                .filter(|x| x.3 <= score.score.rating)
                .cloned()
                .collect();
            f_tuples.reverse(); // oldest → newest (list is time desc)
            f_tuples.sort_by(|a, b| a.3.partial_cmp(&b.3).unwrap_or(std::cmp::Ordering::Equal));
            if f_tuples.is_empty() {
                return Ok(());
            }
        }

        let mut unique_songs: std::collections::HashMap<(String, i64), Vec<(usize, i64, f64)>> =
            std::collections::HashMap::new();
        for (i, x) in tuples.iter().enumerate() {
            unique_songs
                .entry((x.1.clone(), x.2))
                .or_default()
                .push((i, x.0, x.3));
        }

        let new_song = (
            score.score.song.song_id.clone().unwrap_or_default(),
            score.score.song.difficulty.unwrap_or(0),
        );

        if unique_songs.len() >= 11
            || (unique_songs.len() == 10 && !unique_songs.contains_key(&new_song))
        {
            if score.is_protected() {
                let r_index = f_tuples[0].0;
                self.update_one_r30(conn, r_index, score).await?;
            } else {
                let r_index = tuples.last().map(|x| x.0).unwrap_or(0);
                self.update_one_r30(conn, r_index, score).await?;
            }
            return Ok(());
        }

        let mut filtered_songs: std::collections::HashMap<(String, i64), Vec<(usize, i64, f64)>> =
            unique_songs
                .iter()
                .filter(|(_, v)| v.len() > 1)
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();

        if unique_songs.contains_key(&new_song) && !filtered_songs.contains_key(&new_song) {
            if let Some(v) = unique_songs.get(&new_song) {
                filtered_songs.insert(new_song.clone(), v.clone());
            }
        }

        if score.is_protected() {
            for x in &f_tuples {
                if filtered_songs.contains_key(&(x.1.clone(), x.2)) {
                    self.update_one_r30(conn, x.0, score).await?;
                    return Ok(());
                }
            }
            Ok(())
        } else {
            let mut max_idx: i64 = -1;
            let mut max_r_index: i64 = -1;
            for v in filtered_songs.values() {
                for y in v {
                    if (y.0 as i64) > max_idx {
                        max_idx = y.0 as i64;
                        max_r_index = y.1;
                    }
                }
            }
            self.update_one_r30(conn, max_r_index, score).await?;
            Ok(())
        }
    }
}

// ============================ UserScoreList ============================

pub struct UserScoreList;

impl UserScoreList {
    /// UserScoreList.select_from_user: best scores ordered by rating desc.
    pub async fn select_from_user(
        conn: Conn<'_>,
        user_id: i64,
        limit: i64,
        offset: i64,
        sort: &[SortSpec],
    ) -> ArcResult<Vec<UserScore>> {
        let mut order: Vec<String> = sort
            .iter()
            .map(|s| format!("{} {}", s.column, s.order))
            .collect();
        if !order.iter().any(|o| o.starts_with("rating")) {
            order.push("rating DESC".into());
        }
        let mut sql = format!(
            "select * from best_score where user_id = ? order by {}",
            order.join(", ")
        );
        if limit >= 0 {
            sql.push_str(" limit ? offset ?");
        }
        let mut q = sqlx::query_as::<
            _,
            (
                i64,
                String,
                i64,
                i64,
                i64,
                i64,
                i64,
                i64,
                i64,
                i64,
                i64,
                i64,
                i64,
                f64,
                f64,
            ),
        >(&sql)
        .bind(user_id);
        if limit >= 0 {
            q = q.bind(limit).bind(offset);
        }
        let rows = q.fetch_all(&mut **conn).await?;
        Ok(rows.iter().map(UserScore::from_list).collect())
    }

    /// Select song names for all scores.
    pub async fn select_song_name(conn: Conn<'_>, scores: &mut [UserScore]) -> ArcResult<()> {
        for score in scores.iter_mut() {
            let row: Option<(String,)> = sqlx::query_as("select name from chart where song_id = ?")
                .bind(score.score.song.song_id.clone().unwrap_or_default())
                .fetch_optional(&mut **conn)
                .await?;
            score.score.song.song_name = Some(row.map(|r| r.0).unwrap_or_default());
        }
        Ok(())
    }
}
