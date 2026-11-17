//! server/score.py routes.

use axum::extract::Request;
use axum::response::Response;
use serde_json::{json, Value};

use crate::config::config;
use crate::constant::WORLD_VALUE_NAME_ENUM;
use crate::core::course::CoursePlay;
use crate::core::rank::RankList;
use crate::core::score::UserPlay;
use crate::core::user::{UserInfo, MAX_FRIEND_COUNT};
use crate::error::{ArcError, ArcResult};
use crate::util::{now_millis, rand_range};

use super::{auth_user, handle, RequestData};

async fn with_user<F>(data: &RequestData, f: F) -> ArcResult<Option<Value>>
where
    F: for<'c> FnOnce(
        &'c mut sqlx::Transaction<'static, sqlx::MySql>,
        i64,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = ArcResult<Option<Value>>> + Send + 'c>,
    >,
{
    let user_id = auth_user(data).await?;
    crate::db::with_conn(|tx| f(tx, user_id)).await
}

fn rand_flags(n: usize) -> String {
    (0..n)
        .map(|_| rand_range(0, 2).to_string())
        .collect::<String>()
}

pub async fn score_token(req: Request) -> Response {
    handle(req, |_data| async move {
        Ok(Some(json!({"token": "1145141919810"})))
    })
    .await
}

pub async fn score_token_world(req: Request) -> Response {
    handle(req, |data| async move {
        let stamina_multiply = data
            .query_i64("stamina_multiply", Some(1))
            .unwrap_or(1)
            .max(1);
        let fragment_multiply = data
            .query_i64("fragment_multiply", Some(100))
            .unwrap_or(100)
            .max(100);
        let prog_boost_multiply = data
            .query_i64("prog_boost_multiply", Some(0))
            .unwrap_or(0)
            .max(0);
        let beyond_boost_gauge_use = data
            .query_i64("beyond_boost_gauge_use", Some(0))
            .unwrap_or(0)
            .max(0);
        let skill_id = data.query_opt("skill_id").unwrap_or("").to_string();
        let sealed = data.query_opt("is_skill_sealed").unwrap_or("");
        let song_id = data.query_opt("song_id").unwrap_or("").to_string();
        let difficulty = data.query_i64("difficulty", None);

        let mut skill_cytusii_flag: Option<String> = None;
        let mut skill_chinatsu_flag: Option<String> = None;
        if (skill_id == "skill_ilith_ivy" || skill_id == "skill_hikari_vanessa")
            && sealed == "false"
        {
            skill_cytusii_flag = Some(rand_flags(5));
        }
        if skill_id == "skill_chinatsu" && sealed == "false" {
            skill_chinatsu_flag = Some(rand_flags(7));
        }
        let skill_flag = skill_cytusii_flag
            .clone()
            .or_else(|| skill_chinatsu_flag.clone());

        with_user(&data, move |tx, user_id| {
            Box::pin(async move {
                let mut user = UserInfo::new(user_id);
                let mut play = UserPlay::new(user_id);
                play.score.song.set_chart(Some(song_id.clone()), difficulty);
                play.set_play_state_for_world(
                    tx,
                    &mut user,
                    stamina_multiply,
                    fragment_multiply,
                    prog_boost_multiply,
                    beyond_boost_gauge_use,
                    skill_cytusii_flag.clone(),
                    skill_chinatsu_flag.clone(),
                )
                .await?;

                let mut play_parameters = serde_json::Map::new();
                if let (Some(flag), true) = (&skill_flag, !skill_id.is_empty()) {
                    let names: Vec<&str> = flag
                        .chars()
                        .map(|c| {
                            let idx = c.to_digit(10).unwrap_or(0) as usize;
                            WORLD_VALUE_NAME_ENUM.get(idx).copied().unwrap_or("frag")
                        })
                        .collect();
                    play_parameters.insert(skill_id.clone(), json!(names));
                }
                if play.invasion_flag == Some(1) {
                    play_parameters.insert("invasion_start".into(), json!(true));
                } else if play.invasion_flag == Some(2) {
                    play_parameters.insert("invasion_hard".into(), json!(true));
                }

                Ok(Some(json!({
                    "stamina": user.stamina.stamina(),
                    "max_stamina_ts": user.stamina.max_stamina_ts,
                    "token": play.song_token,
                    "play_parameters": Value::Object(play_parameters),
                })))
            })
        })
        .await
    })
    .await
}

pub async fn score_token_course(req: Request) -> Response {
    handle(req, |data| async move {
        let use_course_skip_purchase = data.query_bool("use_course_skip_purchase", false);
        let previous_token = data.query_opt("previous_token").map(str::to_string);
        let course_id = data.query_opt("course_id").map(str::to_string);
        with_user(&data, move |tx, user_id| {
            Box::pin(async move {
                let mut user = UserInfo::new(user_id);
                let mut play = UserPlay::new(user_id);
                play.song_token = previous_token.clone();
                play.get_play_state(tx, &mut user).await?;

                let mut status = "created";
                if play.course_play_state == Some(-1) {
                    let course_id =
                        course_id.ok_or_else(|| ArcError::new("Missing course_id.").status(400))?;
                    let course = CoursePlay::new(user_id, course_id.clone());
                    play.course_play = Some(course);
                    play.set_play_state_for_course(
                        tx,
                        &mut user,
                        use_course_skip_purchase,
                        Some(course_id),
                    )
                    .await?;
                } else if let Some(state) = play.course_play_state {
                    if (0..=3).contains(&state) {
                        play.update_token_for_course(tx, &mut user).await?;
                    } else {
                        play.clear_play_state(tx, user_id).await?;
                        user.select_user_about_stamina(tx).await?;
                        status = if state == 4 { "cleared" } else { "failed" };
                    }
                }

                Ok(Some(json!({
                    "stamina": user.stamina.stamina(),
                    "max_stamina_ts": user.stamina.max_stamina_ts,
                    "token": play.song_token,
                    "status": status,
                })))
            })
        })
        .await
    })
    .await
}

pub async fn song_score_post(req: Request) -> Response {
    handle(req, |data| async move {
        let form_int = |key: &str| -> ArcResult<i64> {
            data.form_req(key)?
                .parse()
                .map_err(|_| ArcError::new(format!("Invalid int `{key}`.")))
        };
        let form_opt_int = |key: &str| -> Option<i64> {
            data.form_opt(key).and_then(|v| v.parse().ok())
        };

        let song_token = data.form_req("song_token")?.to_string();
        let song_hash = data.form_req("song_hash")?.to_string();
        let song_id = data.form_req("song_id")?.to_string();
        let difficulty = data.form_req("difficulty")?.parse::<i64>().ok();
        let score = form_int("score")?;
        let shiny = form_int("shiny_perfect_count")?;
        let perfect = form_int("perfect_count")?;
        let near = form_int("near_count")?;
        let miss = form_int("miss_count")?;
        let health = form_int("health")?;
        let modifier = form_int("modifier")?;
        let clear_type = form_int("clear_type")?;
        let beyond_gauge = form_int("beyond_gauge")?;
        let submission_hash = data.form_req("submission_hash")?.to_string();
        let combo_interval_bonus = form_opt_int("combo_interval_bonus");
        let hp_interval_bonus = form_opt_int("hp_interval_bonus");
        let fever_bonus = form_opt_int("fever_bonus");
        let rank_bonus = form_opt_int("rank_bonus");
        let maya_gauge = form_opt_int("maya_gauge");
        let nextstage_bonus = form_opt_int("nextstage_bonus");
        let highest_health = form_opt_int("highest_health");
        let lowest_health = form_opt_int("lowest_health");
        let room_code = data.form_opt("room_code").map(str::to_string);
        let room_total_score = form_opt_int("room_total_score");
        let room_total_players = form_opt_int("room_total_players");
        let mut form_map = serde_json::Map::new();
        for (k, v) in &data.form {
            form_map.insert(k.clone(), json!(v));
        }
        let form_snapshot = Value::Object(form_map);

        with_user(&data, move |tx, user_id| {
            Box::pin(async move {
                let mut user = UserInfo::new(user_id);
                let mut play = UserPlay::new(user_id);
                play.song_token = Some(song_token.clone());
                play.song_hash = Some(song_hash.clone());
                play.score.song.set_chart(Some(song_id.clone()), difficulty);
                play.score.set_score(
                    Some(score),
                    Some(shiny),
                    Some(perfect),
                    Some(near),
                    Some(miss),
                    Some(health),
                    Some(modifier),
                    Some(now_millis()),
                    Some(clear_type),
                );
                play.beyond_gauge = beyond_gauge;
                play.submission_hash = Some(submission_hash.clone());
                play.combo_interval_bonus = combo_interval_bonus;
                play.hp_interval_bonus = hp_interval_bonus;
                play.fever_bonus = fever_bonus;
                play.rank_bonus = rank_bonus;
                play.maya_gauge = maya_gauge;
                play.nextstage_bonus = nextstage_bonus;
                play.highest_health = highest_health;
                play.lowest_health = lowest_health;
                play.room_code = room_code.clone();
                play.room_total_score = room_total_score;
                play.room_total_players = room_total_players;

                if let Some(reason) = play.get_invalid_reason(false) {
                    log::warn!(
                        "Invalid score for user `{user_id}`: {reason} | form: {form_snapshot}"
                    );
                    return Err(ArcError::input("Invalid score.").with_code(107));
                }
                if config().allow_all_score {
                    if let Some(reason) = play.get_invalid_reason(true) {
                        log::info!(
                            "Score check bypassed for user `{user_id}`: {reason} | form: {form_snapshot}"
                        );
                    }
                }
                play.upload_score(tx, &mut user).await?;
                Ok(Some(play.to_dict(tx, &mut user).await?))
            })
        })
        .await
    })
    .await
}

pub async fn song_score_top(req: Request) -> Response {
    handle(req, |data| async move {
        let song_id = data.query_opt("song_id").unwrap_or("").to_string();
        let difficulty = data.query_i64("difficulty", None);
        with_user(&data, move |tx, _user_id| {
            Box::pin(async move {
                let mut rank = RankList::new();
                rank.song.set_chart(Some(song_id.clone()), difficulty);
                rank.select_top(tx).await?;
                Ok(Some(json!(rank.to_dict_list())))
            })
        })
        .await
    })
    .await
}

pub async fn song_score_me(req: Request) -> Response {
    handle(req, |data| async move {
        let song_id = data.query_opt("song_id").unwrap_or("").to_string();
        let difficulty = data.query_i64("difficulty", None);
        with_user(&data, move |tx, user_id| {
            Box::pin(async move {
                let mut user = UserInfo::new(user_id);
                let mut rank = RankList::new();
                rank.song.set_chart(Some(song_id.clone()), difficulty);
                rank.select_me(tx, &mut user).await?;
                Ok(Some(json!(rank.to_dict_list())))
            })
        })
        .await
    })
    .await
}

pub async fn song_score_friend(req: Request) -> Response {
    handle(req, |data| async move {
        song_score_friend_inner(&data, None).await
    })
    .await
}

/// Shared with /compose/aggregate.
pub async fn song_score_friend_inner(
    data: &RequestData,
    user_id: Option<i64>,
) -> ArcResult<Option<Value>> {
    let song_id = data.query_opt("song_id").unwrap_or("").to_string();
    let difficulty = data.query_i64("difficulty", None);
    let user_id = match user_id {
        Some(u) => u,
        None => auth_user(data).await?,
    };
    crate::db::with_conn(move |tx| {
        Box::pin(async move {
            let mut user = UserInfo::new(user_id);
            let mut rank = RankList::new();
            rank.song.set_chart(Some(song_id.clone()), difficulty);
            rank.select_friend(tx, &mut user, MAX_FRIEND_COUNT).await?;
            Ok(Some(json!(rank.to_dict_list())))
        })
    })
    .await
}
