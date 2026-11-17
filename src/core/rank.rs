//! Song rank lists, ported from core/rank.py.

use serde_json::{json, Value};
use sqlx::{MySql, Transaction};

use crate::error::ArcResult;

use super::score::UserScore;
use super::song::Chart;
use super::user::UserInfo;

pub type Conn<'a> = &'a mut Transaction<'static, MySql>;

type ScoreRow = (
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
);

pub struct RankList {
    pub song: Chart,
    pub limit: i64,
    pub list: Vec<Value>,
}

impl Default for RankList {
    fn default() -> Self {
        Self {
            song: Chart::default(),
            limit: 20,
            list: Vec::new(),
        }
    }
}

impl RankList {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn to_dict_list(&self) -> Vec<Value> {
        self.list.clone()
    }

    fn score_table(&self) -> String {
        super::download::score_table_for(&self.song.song_id.clone().unwrap_or_default()).to_string()
    }

    /// Build one rank entry (UserScore.to_dict with user info).
    async fn build_entry(
        conn: Conn<'_>,
        row: &ScoreRow,
        chart: &Chart,
        rank: i64,
    ) -> ArcResult<Value> {
        let user_id = row.0;
        let mut us = UserScore::from_list(row);
        us.score.song = chart.clone();
        us.rank = Some(rank);

        let user_row: Option<(Option<String>, Option<i64>, Option<i64>, Option<i64>, Option<i64>, Option<i64>)> =
            sqlx::query_as(
                "select name, character_id, is_skill_sealed, is_char_uncapped, is_char_uncapped_override, favorite_character from user where user_id=?",
            )
            .bind(user_id)
            .fetch_optional(&mut **conn)
            .await?;
        let (name, character_id, sealed, uncapped, override_, favorite) =
            user_row.unwrap_or_default();

        let mut displayed_id = character_id.unwrap_or(0);
        let mut displayed_uncapped = uncapped.unwrap_or(0) == 1;
        if let Some(fav) = favorite {
            if fav != -1 {
                let fav_row: Option<(i64, i64)> = sqlx::query_as(
                    "select is_uncapped, is_uncapped_override from user_char where user_id=? and character_id=?",
                )
                .bind(user_id)
                .bind(fav)
                .fetch_optional(&mut **conn)
                .await?;
                if let Some((u, o)) = fav_row {
                    displayed_id = fav;
                    displayed_uncapped = u == 1 && o != 1;
                }
            }
        }
        if override_.unwrap_or(0) == 1 && displayed_id == character_id.unwrap_or(0) {
            displayed_uncapped = false;
        }

        let mut r = us.score.to_dict();
        r["best_clear_type"] = json!(us.score.best_clear_type);
        r["user_id"] = json!(user_id);
        r["name"] = json!(name.unwrap_or_default());
        r["is_skill_sealed"] = json!(sealed.unwrap_or(0) == 1);
        r["is_char_uncapped"] = json!(displayed_uncapped);
        r["character"] = json!(displayed_id);
        r["rank"] = json!(rank);
        Ok(r)
    }

    /// RankList.select_top
    pub async fn select_top(&mut self, conn: Conn<'_>) -> ArcResult<()> {
        let table = self.score_table();
        let sql = if self.limit >= 0 {
            format!(
                "select * from {table} where song_id = ? and difficulty = ? order by score DESC, time_played DESC limit ?"
            )
        } else {
            format!(
                "select * from {table} where song_id = ? and difficulty = ? order by score DESC, time_played DESC"
            )
        };
        let mut q = sqlx::query_as::<_, ScoreRow>(&sql)
            .bind(self.song.song_id.clone().unwrap_or_default())
            .bind(self.song.difficulty.unwrap_or(0));
        if self.limit >= 0 {
            q = q.bind(self.limit);
        }
        let rows = q.fetch_all(&mut **conn).await?;
        let mut list = Vec::new();
        let mut rank = 0i64;
        for row in rows {
            rank += 1;
            list.push(Self::build_entry(conn, &row, &self.song, rank).await?);
        }
        self.list = list;
        Ok(())
    }

    /// RankList.select_friend
    pub async fn select_friend(
        &mut self,
        conn: Conn<'_>,
        user: &mut UserInfo,
        limit: i64,
    ) -> ArcResult<()> {
        self.limit = limit;
        let mut user_ids = vec![user.user_id];
        user_ids.extend(user.friend_ids(conn).await?);
        if user_ids.is_empty() {
            return Ok(());
        }
        let table = self.score_table();
        let placeholders = vec!["?"; user_ids.len()].join(",");
        let sql = format!(
            "select * from {table} where user_id in ({placeholders}) and song_id = ? and difficulty = ? order by score DESC, time_played DESC limit ?"
        );
        let mut q = sqlx::query_as::<_, ScoreRow>(&sql);
        for id in &user_ids {
            q = q.bind(id);
        }
        q = q
            .bind(self.song.song_id.clone().unwrap_or_default())
            .bind(self.song.difficulty.unwrap_or(0))
            .bind(if limit >= 0 { limit } else { 9_999_999 });
        let rows = q.fetch_all(&mut **conn).await?;
        let mut list = Vec::new();
        let mut rank = 0i64;
        for row in rows {
            rank += 1;
            list.push(Self::build_entry(conn, &row, &self.song, rank).await?);
        }
        self.list = list;
        Ok(())
    }

    /// RankList.get_my_rank_parameter
    pub fn get_my_rank_parameter(my_rank: i64, amount: i64, all_limit: i64) -> (i64, i64, bool) {
        let max_local = crate::constant::MY_RANK_MAX_LOCAL_POSITION;
        let max_global = crate::constant::MY_RANK_MAX_GLOBAL_POSITION;
        let mut sql_limit = all_limit;
        let mut sql_offset = 0i64;
        let mut need_myself = false;

        if my_rank <= max_local {
            // near the front
        } else if my_rank > max_global {
            sql_limit -= 1;
            sql_offset = max_global - all_limit + 1;
            need_myself = true;
        } else if amount - my_rank < all_limit - max_local {
            sql_offset = (amount - all_limit).max(0);
        } else if max_local <= my_rank && my_rank < max_global - all_limit + max_local {
            sql_offset = my_rank - max_local;
        } else {
            sql_offset = max_global - all_limit;
        }
        (sql_limit, sql_offset, need_myself)
    }

    /// RankList.select_me
    pub async fn select_me(&mut self, conn: Conn<'_>, user: &mut UserInfo) -> ArcResult<()> {
        let table = self.score_table();
        let song_id = self.song.song_id.clone().unwrap_or_default();
        let difficulty = self.song.difficulty.unwrap_or(0);

        let __sql1 = format!(
            "select score, time_played from {table} where user_id = ? and song_id = ? and difficulty = ?"
        );
        let row: Option<(Option<i64>, Option<i64>)> = sqlx::query_as(&__sql1)
            .bind(user.user_id)
            .bind(&song_id)
            .bind(difficulty)
            .fetch_optional(&mut **conn)
            .await?;
        let Some((Some(my_score), my_time)) = row else {
            return Ok(());
        };
        let my_time = my_time.unwrap_or(0);

        let __sql2 = format!(
            "select count(*) from {table} where song_id = ? and difficulty = ? and ( score > ? or (score = ? and time_played > ?) )"
        );
        let higher: (i64,) = sqlx::query_as(&__sql2)
            .bind(&song_id)
            .bind(difficulty)
            .bind(my_score)
            .bind(my_score)
            .bind(my_time)
            .fetch_one(&mut **conn)
            .await?;
        let my_rank = higher.0 + 1;

        let __sql3 = format!("select count(*) from {table} where song_id=? and difficulty=?");
        let total: (i64,) = sqlx::query_as(&__sql3)
            .bind(&song_id)
            .bind(difficulty)
            .fetch_one(&mut **conn)
            .await?;

        let (sql_limit, sql_offset, need_myself) =
            Self::get_my_rank_parameter(my_rank, total.0, self.limit);

        let __sql4 = format!(
            "select * from {table} where song_id = ? and difficulty = ? order by score DESC, time_played DESC limit ? offset ?"
        );
        let rows: Vec<ScoreRow> = sqlx::query_as(&__sql4)
            .bind(&song_id)
            .bind(difficulty)
            .bind(sql_limit)
            .bind(sql_offset)
            .fetch_all(&mut **conn)
            .await?;

        let mut list = Vec::new();
        let mut rank = if sql_offset > 0 { sql_offset } else { 0 };
        for row in rows {
            rank += 1;
            list.push(Self::build_entry(conn, &row, &self.song, rank).await?);
        }

        if need_myself {
            // append own score with rank -1
            let __sql5 = format!(
                "select * from {table} where user_id = ? and song_id = ? and difficulty = ?"
            );
            let own: Option<ScoreRow> = sqlx::query_as(&__sql5)
                .bind(user.user_id)
                .bind(&song_id)
                .bind(difficulty)
                .fetch_optional(&mut **conn)
                .await?;
            if let Some(row) = own {
                let mut entry = Self::build_entry(conn, &row, &self.song, -1).await?;
                entry["rank"] = json!(-1);
                list.push(entry);
            }
        }

        self.list = list;
        Ok(())
    }
}
