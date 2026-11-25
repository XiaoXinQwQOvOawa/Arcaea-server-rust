//! Server operations (admin API `/system/operations`), ported from core/operation.py.

use serde_json::Value;
use sha2::Digest;
use sqlx::{MySql, Transaction};

use crate::error::{ArcError, ArcResult};

use super::bundle::BundleParser;
use super::download::{
    clear_all_cache, has_songlist, initialize_song_cache, songlist_songs_without_idx,
};
use super::save::SaveData;
use super::score::{Potential, Score};
use super::world::MapParser;

pub type Conn<'a> = &'a mut Transaction<'static, MySql>;

/// Operation names in Python subclass definition order.
pub const OPERATION_NAMES: &[&str] = &[
    "refresh_all_score_rating",
    "refresh_song_file_cache",
    "migrate_unindexed_song_scores",
    "refresh_content_bundle_cache",
    "refresh_world_map_cache",
    "save_update_score",
    "unlock_user_item",
    "delete_user_score",
    "delete_one_user",
];

/// Run an operation by name with JSON params (api/system.py).
pub async fn run_operation(name: &str, params: &Value) -> ArcResult<()> {
    match name {
        "refresh_all_score_rating" => refresh_all_score_rating().await,
        "refresh_song_file_cache" => refresh_song_file_cache().await,
        "migrate_unindexed_song_scores" => migrate_unindexed_song_scores().await,
        "refresh_content_bundle_cache" => {
            BundleParser::re_init();
            Ok(())
        }
        "refresh_world_map_cache" => MapParser::parse().await,
        "save_update_score" => {
            let user_id = params.get("user_id").and_then(|v| v.as_i64());
            save_update_score(user_id).await
        }
        "unlock_user_item" => {
            let user_id = params.get("user_id").and_then(|v| v.as_i64());
            let method = params
                .get("method")
                .and_then(|v| v.as_str())
                .unwrap_or("unlock");
            let item_types: Vec<String> = params
                .get("item_types")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_else(|| vec!["single".into(), "pack".into()]);
            unlock_user_item(user_id, method, &item_types).await
        }
        "delete_user_score" => {
            let user_id = params
                .get("user_id")
                .and_then(|v| v.as_i64())
                .ok_or_else(|| ArcError::input("user_id is required"))?;
            delete_user_score(user_id).await
        }
        "delete_one_user" => {
            let user_id = params
                .get("user_id")
                .and_then(|v| v.as_i64())
                .ok_or_else(|| ArcError::input("user_id is required"))?;
            delete_one_user(user_id).await
        }
        _ => Err(ArcError::new(format!("No such operation: `{name}`")).status(404)),
    }
}

// ---------------- RefreshAllScoreRating ----------------

async fn refresh_all_score_rating() -> ArcResult<()> {
    crate::db::with_conn(|tx| {
        Box::pin(async move {
            let charts: Vec<(String, Option<i64>, Option<i64>, Option<i64>, Option<i64>, Option<i64>)> =
                sqlx::query_as(
                    "select song_id, rating_pst, rating_prs, rating_ftr, rating_byn, rating_etr from chart",
                )
                .fetch_all(&mut **tx)
                .await?;
            let songs: Vec<String> = charts.iter().map(|c| c.0.clone()).collect();
            drop(charts.clone());

            if songs.is_empty() {
                sqlx::query("update best_score set rating=0")
                    .execute(&mut **tx)
                    .await?;
            } else {
                let placeholders = vec!["?"; songs.len()].join(",");
let __sql1 = format!(
                    "update best_score set rating=0 where song_id not in ({placeholders})"
                );
                                let mut q = sqlx::query(&__sql1);
                for s in &songs {
                    q = q.bind(s);
                }
                q.execute(&mut **tx).await?;
            }

            for chart in &charts {
                let song_id = &chart.0;
                let ratings = [chart.1, chart.2, chart.3, chart.4, chart.5];
                for j in 0..5i64 {
                    let defnum = match ratings[j as usize] {
                        Some(v) if v > 0 => v as f64 / 10.0,
                        _ => -10.0,
                    };
                    let rows: Vec<(i64, i64, i64, i64, i64, i64, i64)> = sqlx::query_as(
                        "select user_id, score, shiny_perfect_count, perfect_count, near_count, miss_count, clear_type from best_score where song_id=? and difficulty=?",
                    )
                    .bind(song_id)
                    .bind(j)
                    .fetch_all(&mut **tx)
                    .await?;
                    for (user_id, score, shiny, perfect, near, miss, clear_type) in rows {
                        let ptt = Score::calculate_rating(defnum, score, clear_type).max(0.0);
                        let score_v2 = Score::calculate_score_v2(defnum, shiny, perfect, near, miss);
                        sqlx::query(
                            "update best_score set rating=?, score_v2=? where user_id=? and song_id=? and difficulty=?",
                        )
                        .bind(ptt)
                        .bind(score_v2)
                        .bind(user_id)
                        .bind(song_id)
                        .bind(j)
                        .execute(&mut **tx)
                        .await?;
                    }
                }
            }

            // recent30 ratings
            let mut song_defum: std::collections::HashMap<String, [f64; 5]> =
                std::collections::HashMap::new();
            for chart in &charts {
                let ratings = [chart.1, chart.2, chart.3, chart.4, chart.5];
                let mut arr = [-10.0; 5];
                for j in 0..5usize {
                    arr[j] = match ratings[j] {
                        Some(v) if v > 0 => v as f64 / 10.0,
                        _ => -10.0,
                    };
                }
                song_defum.insert(chart.0.clone(), arr);
            }

            let users: Vec<(i64,)> = sqlx::query_as("select user_id from user")
                .fetch_all(&mut **tx)
                .await?;
            for (user_id,) in users {
                let rows: Vec<(i64, String, i64, i64, i64)> = sqlx::query_as(
                    "select r_index, song_id, difficulty, score, clear_type from recent30 where user_id = ?",
                )
                .bind(user_id)
                .fetch_all(&mut **tx)
                .await?;
                for (r_index, song_id, difficulty, score, clear_type) in rows {
                    let defnum = song_defum
                        .get(&song_id)
                        .map(|arr| arr[difficulty.clamp(0, 4) as usize])
                        .unwrap_or(-10.0);
                    let ptt = Score::calculate_rating(defnum, score, clear_type).max(0.0);
                    sqlx::query("update recent30 set rating=? where user_id=? and r_index=?")
                        .bind(ptt)
                        .bind(user_id)
                        .bind(r_index)
                        .execute(&mut **tx)
                        .await?;
                }
            }
            Ok(())
        })
    })
    .await
}

// ---------------- RefreshSongFileCache ----------------

async fn refresh_song_file_cache() -> ArcResult<()> {
    clear_all_cache();
    initialize_song_cache().await?;
    migrate_unindexed_song_scores().await
}

// ---------------- MigrateUnindexedSongScores ----------------

pub const SONG_IDX_MIGRATION_MARKER: &str = "song_idx_migration_v1";

fn filter_save_column(value: &str, unindexed: &std::collections::HashSet<String>) -> String {
    let Ok(mut data) = serde_json::from_str::<Value>(value) else {
        return value.to_string();
    };
    let Some(entries) = data.get("").and_then(|v| v.as_array()).cloned() else {
        return value.to_string();
    };
    let filtered: Vec<Value> = entries
        .into_iter()
        .filter(|item| {
            if !item.is_object() {
                return true;
            }
            match item.get("song_id").and_then(|v| v.as_str()) {
                Some(song_id) => !unindexed.contains(song_id),
                None => true,
            }
        })
        .collect();
    data[""] = Value::Array(filtered);
    data.to_string()
}

async fn exec_with_ids(
    tx: &mut Transaction<'static, MySql>,
    sql: &str,
    ids: &[String],
) -> ArcResult<()> {
    let mut q = sqlx::query(sql);
    for id in ids {
        q = q.bind(id);
    }
    q.execute(&mut **tx).await?;
    Ok(())
}

async fn fetch_user_ids_with_ids(
    tx: &mut Transaction<'static, MySql>,
    sql: &str,
    ids: &[String],
) -> ArcResult<Vec<i64>> {
    let mut q = sqlx::query_as::<_, (i64,)>(sql);
    for id in ids {
        q = q.bind(id);
    }
    let rows = q.fetch_all(&mut **tx).await?;
    Ok(rows.into_iter().map(|r| r.0).collect())
}

pub async fn migrate_unindexed_song_scores() -> ArcResult<()> {
    if !has_songlist() {
        return Err(ArcError::config_error(
            "Cannot migrate scores without a loaded songlist.",
        ));
    }
    let mut unindexed_ids = songlist_songs_without_idx();
    unindexed_ids.sort();
    let digest = {
        let mut h = sha2::Sha256::new();
        h.update(unindexed_ids.join("\n").as_bytes());
        hex::encode(h.finalize())
    };
    let unindexed_set: std::collections::HashSet<String> = unindexed_ids.iter().cloned().collect();

    crate::db::with_conn(|tx| {
        Box::pin(async move {
            let marker: Option<(Option<String>,)> =
                sqlx::query_as("select value from config where id = ?")
                    .bind(SONG_IDX_MIGRATION_MARKER)
                    .fetch_optional(&mut **tx)
                    .await?;
            if marker.and_then(|m| m.0).as_deref() == Some(digest.as_str()) {
                return Ok(());
            }

            let placeholders = vec!["?"; unindexed_ids.len()].join(",");
            let where_clause = if placeholders.is_empty() {
                "1=0".to_string()
            } else {
                format!("song_id in ({placeholders})")
            };
            let ids = &unindexed_ids;

            exec_with_ids(
                tx,
                &format!(
                    "insert ignore into unindexed_best_score select * from best_score where {where_clause}"
                ),
                ids,
            )
            .await?;
            exec_with_ids(
                tx,
                &format!(
                    "insert ignore into log_unindexed_score select * from log_user_score where {where_clause}"
                ),
                ids,
            )
            .await?;
            exec_with_ids(
                tx,
                &format!(
                    "update unindexed_best_score set rating = 0, score_v2 = 0 where {where_clause}"
                ),
                ids,
            )
            .await?;
            exec_with_ids(
                tx,
                &format!("update log_unindexed_score set rating = 0 where {where_clause}"),
                ids,
            )
            .await?;
            exec_with_ids(
                tx,
                &format!("delete from best_score where {where_clause}"),
                ids,
            )
            .await?;
            exec_with_ids(
                tx,
                &format!("delete from log_user_score where {where_clause}"),
                ids,
            )
            .await?;
            let mut affected_users: std::collections::HashSet<i64> = fetch_user_ids_with_ids(
                tx,
                &format!("select distinct user_id from unindexed_best_score where {where_clause}"),
                ids,
            )
            .await?
            .into_iter()
            .collect();

            // recent30: delete + resequence indexes
            let recent_users = fetch_user_ids_with_ids(
                tx,
                &format!("select distinct user_id from recent30 where {where_clause}"),
                ids,
            )
            .await?;
            affected_users.extend(recent_users.iter().copied());
            exec_with_ids(
                tx,
                &format!("delete from recent30 where {where_clause}"),
                ids,
            )
            .await?;
            for user_id in recent_users {
                let rows: Vec<(i64, String, i64, i64, i64, i64, i64, i64, i64, i64, i64, f64)> =
                    sqlx::query_as(
                        "select time_played, song_id, difficulty, score, shiny_perfect_count, perfect_count, near_count, miss_count, health, modifier, clear_type, rating from recent30 where user_id = ? order by time_played desc",
                    )
                    .bind(user_id)
                    .fetch_all(&mut **tx)
                    .await?;
                sqlx::query("delete from recent30 where user_id = ?")
                    .bind(user_id)
                    .execute(&mut **tx)
                    .await?;
                for (index, row) in rows.into_iter().enumerate() {
                    sqlx::query(
                        "insert into recent30 values(?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                    )
                    .bind(user_id)
                    .bind(index as i64)
                    .bind(row.0)
                    .bind(row.1)
                    .bind(row.2)
                    .bind(row.3)
                    .bind(row.4)
                    .bind(row.5)
                    .bind(row.6)
                    .bind(row.7)
                    .bind(row.8)
                    .bind(row.9)
                    .bind(row.10)
                    .bind(row.11)
                    .execute(&mut **tx)
                    .await?;
                }
            }

            if !placeholders.is_empty() {
                exec_with_ids(
                    tx,
                    &format!(
                        "update user set rating = 0 where song_id is not null and {where_clause}"
                    ),
                    ids,
                )
                .await?;
                exec_with_ids(
                    tx,
                    &format!(
                        "update deleted_user set rating = 0 where song_id is not null and {where_clause}"
                    ),
                    ids,
                )
                .await?;
                exec_with_ids(
                    tx,
                    &format!(
                        "insert ignore into deleted_unindexed_best_score select * from deleted_best_score where {where_clause}"
                    ),
                    ids,
                )
                .await?;
                exec_with_ids(
                    tx,
                    &format!(
                        "update deleted_unindexed_best_score set rating = 0, score_v2 = 0 where {where_clause}"
                    ),
                    ids,
                )
                .await?;
                exec_with_ids(
                    tx,
                    &format!("delete from deleted_best_score where {where_clause}"),
                    ids,
                )
                .await?;
                exec_with_ids(
                    tx,
                    &format!("delete from deleted_recent30 where {where_clause}"),
                    ids,
                )
                .await?;
                exec_with_ids(
                    tx,
                    &format!("delete from songplay_token where {where_clause}"),
                    ids,
                )
                .await?;
                sqlx::query(
                    "update user u
                       set world_rank_score = coalesce((
                           select cast(sum(s.score_v2) as signed)
                           from best_score s
                           join chart ch on ch.song_id = s.song_id
                           where s.user_id = u.user_id
                             and ((s.difficulty = 2 and ch.rating_ftr > 0)
                               or (s.difficulty = 3 and ch.rating_byn > 0)
                               or (s.difficulty = 4 and ch.rating_etr > 0))
                       ), 0)",
                )
                .execute(&mut **tx)
                .await?;
            }

            for table in ["user_save", "deleted_user_save"] {
let __sql2 = format!(
                    "select user_id, scores_data, clearlamps_data from {table}"
                );
                                let rows: Vec<(i64, Option<String>, Option<String>)> = sqlx::query_as(&__sql2)
                .fetch_all(&mut **tx)
                .await?;
                for (user_id, scores_data, clearlamps_data) in rows {
                    let sd = scores_data.clone().unwrap_or_default();
                    let cl = clearlamps_data.clone().unwrap_or_default();
                    let filtered_scores = filter_save_column(&sd, &unindexed_set);
                    let filtered_clearlamps = filter_save_column(&cl, &unindexed_set);
                    if filtered_scores != sd || filtered_clearlamps != cl {
let __sql3 = format!(
                            "update {table} set scores_data = ?, clearlamps_data = ? where user_id = ?"
                        );
                                                sqlx::query(&__sql3)
                        .bind(filtered_scores)
                        .bind(filtered_clearlamps)
                        .bind(user_id)
                        .execute(&mut **tx)
                        .await?;
                    }
                }
            }

            let mut affected: Vec<i64> = affected_users.into_iter().collect();
            affected.sort();
            for user_id in affected {
                let mut p = Potential::new(user_id);
                let rating_ptt = p.value(tx).await?;
                sqlx::query("update user set rating_ptt = ? where user_id = ?")
                    .bind(rating_ptt)
                    .bind(user_id)
                    .execute(&mut **tx)
                    .await?;
            }

            sqlx::query("replace into config values(?, ?)")
                .bind(SONG_IDX_MIGRATION_MARKER)
                .bind(&digest)
                .execute(&mut **tx)
                .await?;
            Ok(())
        })
    })
    .await
}

// ---------------- SaveUpdateScore ----------------

async fn save_update_score(user_id: Option<i64>) -> ArcResult<()> {
    crate::db::with_conn(|tx| {
        Box::pin(async move {
            let charts: Vec<(String, Option<i64>, Option<i64>, Option<i64>, Option<i64>, Option<i64>)> =
                sqlx::query_as(
                    "select song_id, rating_pst, rating_prs, rating_ftr, rating_byn, rating_etr from chart",
                )
                .fetch_all(&mut **tx)
                .await?;
            let mut song_chart_const: std::collections::HashMap<String, [i64; 5]> =
                std::collections::HashMap::new();
            for c in &charts {
                song_chart_const.insert(
                    c.0.clone(),
                    [
                        c.1.unwrap_or(-1),
                        c.2.unwrap_or(-1),
                        c.3.unwrap_or(-1),
                        c.4.unwrap_or(-1),
                        c.5.unwrap_or(-1),
                    ],
                );
            }

            let user_ids: Vec<i64> = match user_id {
                Some(u) => vec![u],
                None => {
                    let rows: Vec<(i64,)> = sqlx::query_as("select user_id from user_save")
                        .fetch_all(&mut **tx)
                        .await?;
                    rows.into_iter().map(|r| r.0).collect()
                }
            };

            for uid in user_ids {
                let mut save = SaveData::default();
                if let Err(e) = save.select_scores(tx, uid).await {
                    if user_id.is_some() {
                        return Err(e);
                    }
                    continue;
                }
                let clear_state: std::collections::HashMap<String, i64> = save
                    .clearlamps_data
                    .iter()
                    .filter_map(|i| {
                        let song_id = i.get("song_id")?.as_str()?;
                        let difficulty = i.get("difficulty")?.as_i64()?;
                        let clear_type = i.get("clear_type")?.as_i64()?;
                        Some((format!("{song_id}{difficulty}"), clear_type))
                    })
                    .collect();
                if save.scores_data.is_empty() {
                    continue;
                }
                for i in &save.scores_data {
                    let song_id = i.get("song_id").and_then(|v| v.as_str()).unwrap_or("");
                    let difficulty = i.get("difficulty").and_then(|v| v.as_i64()).unwrap_or(0);
                    let score = i.get("score").and_then(|v| v.as_i64()).unwrap_or(0);
                    let shiny = i
                        .get("shiny_perfect_count")
                        .and_then(|v| v.as_i64())
                        .unwrap_or(0);
                    let perfect = i.get("perfect_count").and_then(|v| v.as_i64()).unwrap_or(0);
                    let near = i.get("near_count").and_then(|v| v.as_i64()).unwrap_or(0);
                    let miss = i.get("miss_count").and_then(|v| v.as_i64()).unwrap_or(0);
                    let health = i.get("health").and_then(|v| v.as_i64()).unwrap_or(0);
                    let modifier = i.get("modifier").and_then(|v| v.as_i64()).unwrap_or(0);
                    let time_played = i.get("time_played").and_then(|v| v.as_i64()).unwrap_or(0);
                    let clear_type = clear_state
                        .get(&format!("{song_id}{difficulty}"))
                        .copied()
                        .unwrap_or(0);

                    let (mut rating, mut score_v2) = (0.0f64, 0.0f64);
                    if let Some(consts) = song_chart_const.get(song_id) {
                        let defnum = consts[difficulty.clamp(0, 4) as usize] as f64 / 10.0;
                        rating = Score::calculate_rating(defnum, score, clear_type).max(0.0);
                        score_v2 = Score::calculate_score_v2(defnum, shiny, perfect, near, miss);
                    }

                    sqlx::query("REPLACE INTO best_score values (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)")
                        .bind(uid)
                        .bind(song_id)
                        .bind(difficulty)
                        .bind(score)
                        .bind(shiny)
                        .bind(perfect)
                        .bind(near)
                        .bind(miss)
                        .bind(health)
                        .bind(modifier)
                        .bind(time_played)
                        .bind(clear_type)
                        .bind(clear_type)
                        .bind(rating)
                        .bind(score_v2)
                        .execute(&mut **tx)
                        .await?;
                }
            }
            Ok(())
        })
    })
    .await
}

// ---------------- UnlockUserItem ----------------

const ALLOW_ITEM_TYPES: &[&str] = &[
    "single",
    "pack",
    "world_song",
    "course_banner",
    "world_unlock",
    "online_banner",
];

async fn unlock_user_item(
    user_id: Option<i64>,
    method: &str,
    item_types: &[String],
) -> ArcResult<()> {
    // Python keeps the caller's list only when every type is allowed, and
    // otherwise falls back to the default ["single", "pack"].
    let item_types: Vec<String> = if item_types
        .iter()
        .all(|t| ALLOW_ITEM_TYPES.contains(&t.as_str()))
    {
        item_types.to_vec()
    } else {
        vec!["single".into(), "pack".into()]
    };
    let unlock = method != "lock";

    crate::db::with_conn(|tx| {
        Box::pin(async move {
            match (user_id, unlock) {
                (Some(uid), true) => {
                    let exists: (i64,) =
                        sqlx::query_as("select exists(select * from user where user_id = ?)")
                            .bind(uid)
                            .fetch_one(&mut **tx)
                            .await?;
                    if exists.0 == 0 {
                        return Err(ArcError::no_data(format!("No such user: `{uid}`")).api(-110));
                    }
                    let placeholders = vec!["?"; item_types.len()].join(",");
                    let __sql4 =
                        format!("select item_id, type from item where type in ({placeholders})");
                    let mut q = sqlx::query_as::<_, (String, String)>(&__sql4);
                    for t in &item_types {
                        q = q.bind(t);
                    }
                    let items = q.fetch_all(&mut **tx).await?;
                    for (item_id, item_type) in items {
                        sqlx::query("INSERT IGNORE INTO user_item values (?, ?, ?, 1)")
                            .bind(uid)
                            .bind(item_id)
                            .bind(item_type)
                            .execute(&mut **tx)
                            .await?;
                    }
                }
                (Some(uid), false) => {
                    let placeholders = vec!["?"; item_types.len()].join(",");
                    let __sql5 = format!(
                        "delete from user_item where user_id = ? and type in ({placeholders})"
                    );
                    let mut q = sqlx::query(&__sql5).bind(uid);
                    for t in &item_types {
                        q = q.bind(t);
                    }
                    q.execute(&mut **tx).await?;
                }
                (None, true) => {
                    let users: Vec<(i64,)> = sqlx::query_as("select user_id from user")
                        .fetch_all(&mut **tx)
                        .await?;
                    let placeholders = vec!["?"; item_types.len()].join(",");
                    let __sql6 =
                        format!("select item_id, type from item where type in ({placeholders})");
                    let mut q = sqlx::query_as::<_, (String, String)>(&__sql6);
                    for t in &item_types {
                        q = q.bind(t);
                    }
                    let items = q.fetch_all(&mut **tx).await?;
                    for (uid,) in users {
                        for (item_id, item_type) in &items {
                            sqlx::query("INSERT IGNORE INTO user_item values (?, ?, ?, 1)")
                                .bind(uid)
                                .bind(item_id)
                                .bind(item_type)
                                .execute(&mut **tx)
                                .await?;
                        }
                    }
                }
                (None, false) => {
                    let placeholders = vec!["?"; item_types.len()].join(",");
                    let __sql7 = format!("delete from user_item where type in ({placeholders})");
                    let mut q = sqlx::query(&__sql7);
                    for t in &item_types {
                        q = q.bind(t);
                    }
                    q.execute(&mut **tx).await?;
                }
            }
            Ok(())
        })
    })
    .await
}

// ---------------- delete helpers ----------------

async fn delete_one_table(
    tx: &mut Transaction<'static, MySql>,
    table: &str,
    user_id: i64,
) -> ArcResult<()> {
    let __sql8 = format!("insert into deleted_{table} select * from {table} where user_id = ?");
    sqlx::query(&__sql8)
        .bind(user_id)
        .execute(&mut **tx)
        .await?;
    let __sql9 = format!("delete from {table} where user_id = ?");
    sqlx::query(&__sql9)
        .bind(user_id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

async fn delete_user_score(user_id: i64) -> ArcResult<()> {
    crate::db::with_conn(|tx| {
        Box::pin(async move {
            delete_one_table(tx, "best_score", user_id).await?;
            delete_one_table(tx, "unindexed_best_score", user_id).await?;
            delete_one_table(tx, "recent30", user_id).await?;
            Ok(())
        })
    })
    .await
}

const DELETE_ONE_USER_TABLES: &[&str] = &[
    "best_score",
    "unindexed_best_score",
    "recent30",
    "user_char",
    "user_char_full",
    "user_course",
    "user_item",
    "user_present",
    "user_redeem",
    "user_role",
    "user_save",
    "user_world",
    "user",
    "user_mission",
    "user_kvdata",
];

async fn delete_one_user(user_id: i64) -> ArcResult<()> {
    crate::db::with_conn(|tx| {
        Box::pin(async move {
            sqlx::query("delete from login where user_id = ?")
                .bind(user_id)
                .execute(&mut **tx)
                .await?;
            sqlx::query("delete from api_login where user_id = ?")
                .bind(user_id)
                .execute(&mut **tx)
                .await?;

            sqlx::query(
                "insert into deleted_friend select * from friend where user_id_me = ? or user_id_other = ?",
            )
            .bind(user_id)
            .bind(user_id)
            .execute(&mut **tx)
            .await?;
            sqlx::query("delete from friend where user_id_me = ? or user_id_other = ?")
                .bind(user_id)
                .bind(user_id)
                .execute(&mut **tx)
                .await?;

            for table in DELETE_ONE_USER_TABLES {
                delete_one_table(tx, table, user_id).await?;
            }
            Ok(())
        })
    })
    .await
}
