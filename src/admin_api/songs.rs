//! api/songs.py

use std::collections::HashMap;

use axum::extract::{Path, Request};
use axum::response::Response;
use serde_json::{json, Value};

use crate::core::rank::RankList;
use crate::core::song::Song;
use crate::db::query::Query;
use crate::error::{ArcError, ArcResult};

use super::{api_handler, api_handler_path, fetch_all_as, AuthUser, JsonSpec, QUERY_KEYS};

pub async fn songs_song_get(Path(params): Path<HashMap<String, String>>, req: Request) -> Response {
    api_handler_path(
        Path(params),
        req,
        &["select", "select_song_info"],
        JsonSpec::none(),
        |_auth, _data, path| async move {
            let song_id = path.get("song_id").cloned().unwrap_or_default();
            crate::db::with_conn(move |tx| {
                Box::pin(async move {
                    let mut s = Song::new(song_id.clone());
                    s.select(tx).await?;
                    Ok(s.to_dict())
                })
            })
            .await
        },
    )
    .await
}

pub async fn songs_song_put(Path(params): Path<HashMap<String, String>>, req: Request) -> Response {
    api_handler_path(
        Path(params),
        req,
        &["change"],
        JsonSpec::optional(vec!["name", "charts"]).must_change(),
        |_auth, data, path| async move {
            let song_id = path.get("song_id").cloned().unwrap_or_default();
            crate::db::with_conn(move |tx| {
                Box::pin(async move {
                    let mut s = Song::new(song_id.clone());
                    let _ = &song_id;
                    s.select(tx).await?;
                    if let Some(name) = data.get("name") {
                        s.name = name.as_str().unwrap_or("").to_string();
                    }
                    if let Some(charts) = data.get("charts").and_then(|v| v.as_array()) {
                        for i in charts {
                            let Some(difficulty) = i.get("difficulty").and_then(|v| v.as_i64())
                            else {
                                continue;
                            };
                            let Some(constant) = i.get("chart_const").and_then(|v| v.as_f64())
                            else {
                                continue;
                            };
                            if (0..5).contains(&difficulty) {
                                s.ratings[difficulty as usize] = (constant * 10.0).round() as i64;
                            }
                        }
                    }
                    s.update(tx).await?;
                    Ok(s.to_dict())
                })
            })
            .await
        },
    )
    .await
}

pub async fn songs_song_delete(
    Path(params): Path<HashMap<String, String>>,
    req: Request,
) -> Response {
    api_handler_path(
        Path(params),
        req,
        &["change"],
        JsonSpec::none(),
        |_auth, _data, path| async move {
            let song_id = path.get("song_id").cloned().unwrap_or_default();
            crate::db::with_conn(move |tx| {
                Box::pin(async move {
                    let s = Song::new(song_id.clone());
                    if !s.select_exists(tx).await? {
                        return Err(ArcError::no_data(format!("No such song: `{song_id}`")));
                    }
                    s.delete(tx).await?;
                    Ok(super::empty_data())
                })
            })
            .await
        },
    )
    .await
}

pub async fn songs_get(req: Request) -> Response {
    let a = vec!["song_id", "name"];
    let b = vec![
        "song_id",
        "name",
        "rating_pst",
        "rating_prs",
        "rating_ftr",
        "rating_byn",
        "rating_etr",
    ];
    api_handler(
        req,
        &["select", "select_song_info"],
        JsonSpec::optional(QUERY_KEYS.to_vec()),
        move |_auth, data| async move {
            let query =
                Query::new(Some(a.clone()), Some(a.clone()), Some(b.clone())).from_dict(&data)?;
            let (sql, params) = query.select_sql("chart", None);
            let rows = crate::db::with_conn(move |tx| {
                Box::pin(async move {
                    fetch_all_as::<(
                        String,
                        Option<String>,
                        Option<i64>,
                        Option<i64>,
                        Option<i64>,
                        Option<i64>,
                        Option<i64>,
                    )>(tx, &sql, &params)
                    .await
                })
            })
            .await?;
            if rows.is_empty() {
                return Err(ArcError::no_data("No data").api(-2));
            }
            let mut list = Vec::new();
            for row in rows {
                let song_id = row.0.clone();
                let mut s = Song::new(song_id);
                s.from_list(&(
                    row.0,
                    row.1,
                    row.2.unwrap_or(-1),
                    row.3.unwrap_or(-1),
                    row.4.unwrap_or(-1),
                    row.5.unwrap_or(-1),
                    row.6.unwrap_or(-1),
                ));
                list.push(s.to_dict());
            }
            Ok(json!(list))
        },
    )
    .await
}

pub async fn songs_post(req: Request) -> Response {
    api_handler(
        req,
        &["change"],
        JsonSpec::required_optional(vec!["song_id", "charts"], vec!["name"]),
        |_auth, data| async move {
            crate::db::with_conn(move |tx| {
                Box::pin(async move {
                    let mut s = Song::new(
                        data.get("song_id")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string(),
                    );
                    s.from_dict(&data)?;
                    if s.select_exists(tx).await? {
                        return Err(ArcError::data_exist(format!(
                            "Song `{}` already exists",
                            s.song_id
                        )));
                    }
                    s.insert(tx).await?;
                    Ok(s.to_dict())
                })
            })
            .await
        },
    )
    .await
}

pub async fn songs_song_difficulty_rank_get(
    Path(params): Path<HashMap<String, String>>,
    req: Request,
) -> Response {
    api_handler_path(
        Path(params),
        req,
        &["select", "select_song_rank", "select_song_rank_top"],
        JsonSpec::optional(vec!["limit"]),
        |auth: AuthUser, data, path| async move {
            let song_id = path.get("song_id").cloned().unwrap_or_default();
            let difficulty: i64 = path
                .get("difficulty")
                .and_then(|v| v.parse().ok())
                .unwrap_or(-1);
            if !(0..=4).contains(&difficulty) {
                return Err(ArcError::input("Difficulty must be 0, 1, 2, 3 or 4"));
            }
            let mut limit = data.get("limit").and_then(|v| v.as_i64()).unwrap_or(20);
            if auth
                .role
                .only_has_powers(&["select_song_rank_top"], &["select", "select_song_rank"])
                && !(0..=20).contains(&limit)
            {
                limit = 20;
            }
            crate::db::with_conn(move |tx| {
                Box::pin(async move {
                    let mut rank = RankList::new();
                    rank.song.set_chart(Some(song_id.clone()), Some(difficulty));
                    rank.limit = limit;
                    rank.select_top(tx).await?;
                    Ok(json!(rank.to_dict_list()))
                })
            })
            .await
        },
    )
    .await
}

#[allow(dead_code)]
fn _v(_: Value, _: ArcResult<()>) {}
