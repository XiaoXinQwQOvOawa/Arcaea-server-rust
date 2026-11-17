//! Chart / Song, ported from core/song.py.

use serde_json::{json, Value};
use sqlx::{MySql, Transaction};

use crate::config::config;
use crate::error::{ArcError, ArcResult};

pub type Conn<'a> = &'a mut Transaction<'static, MySql>;

#[derive(Debug, Clone, Default)]
pub struct Chart {
    pub song_id: Option<String>,
    pub difficulty: Option<i64>,
    /// defnum = chart const * 10
    pub defnum: Option<i64>,
    pub song_name: Option<String>,
}

impl Chart {
    pub fn new(song_id: Option<String>, difficulty: Option<i64>) -> Self {
        Self {
            song_id,
            difficulty,
            defnum: None,
            song_name: None,
        }
    }

    pub fn to_dict(&self) -> Value {
        json!({
            "difficulty": self.difficulty,
            "chart_const": self.chart_const(),
        })
    }

    pub fn to_tuple(&self) -> (String, i64) {
        (
            self.song_id.clone().unwrap_or_default(),
            self.difficulty.unwrap_or(0),
        )
    }

    pub fn chart_const(&self) -> f64 {
        match self.defnum {
            Some(d) if d != 0 => d as f64 / 10.0,
            _ => -1.0,
        }
    }

    pub fn set_chart(&mut self, song_id: Option<String>, difficulty: Option<i64>) {
        self.song_id = song_id;
        self.difficulty = difficulty;
    }

    /// Chart.select: read defnum from chart table.
    pub async fn select(&mut self, conn: Conn<'_>) -> ArcResult<()> {
        let song_id = self
            .song_id
            .clone()
            .ok_or_else(|| ArcError::input("song_id is None"))?;
        let row: Option<(Option<i64>, Option<i64>, Option<i64>, Option<i64>, Option<i64>)> =
            sqlx::query_as(
                "select rating_pst, rating_prs, rating_ftr, rating_byn, rating_etr from chart where song_id=?",
            )
            .bind(&song_id)
            .fetch_optional(&mut **conn)
            .await?;
        match row {
            Some(r) => {
                let difficulty = self.difficulty.unwrap_or(0).clamp(0, 4) as usize;
                self.defnum = [r.0, r.1, r.2, r.3, r.4][difficulty];
                Ok(())
            }
            None => {
                if config().allow_score_with_no_song {
                    self.defnum = Some(-10);
                    Ok(())
                } else {
                    Err(
                        ArcError::no_data(format!("The song `{song_id}` does not exist."))
                            .with_code(120),
                    )
                }
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct Song {
    pub song_id: String,
    pub name: String,
    /// rating_pst..rating_etr
    pub ratings: [i64; 5],
}

impl Song {
    pub fn new(song_id: String) -> Self {
        Self {
            song_id,
            name: String::new(),
            ratings: [-1; 5],
        }
    }

    pub fn to_dict(&self) -> Value {
        json!({
            "song_id": self.song_id,
            "name": self.name,
            "charts": (0..5)
                .map(|i| json!({"difficulty": i, "chart_const": self.ratings[i] as f64 / 10.0}))
                .collect::<Vec<_>>(),
        })
    }

    pub fn from_list(&mut self, row: &(String, Option<String>, i64, i64, i64, i64, i64)) {
        if self.song_id.is_empty() {
            self.song_id = row.0.clone();
        }
        self.name = row.1.clone().unwrap_or_default();
        self.ratings = [row.2, row.3, row.4, row.5, row.6];
    }

    pub fn from_dict(&mut self, d: &Value) -> ArcResult<()> {
        self.song_id = d
            .get("song_id")
            .and_then(|v| v.as_str())
            .ok_or_else(|| ArcError::input("song_id is required"))?
            .to_string();
        self.name = d
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        self.ratings = [-10; 5];
        if let Some(charts) = d.get("charts").and_then(|v| v.as_array()) {
            for chart in charts {
                let difficulty = chart
                    .get("difficulty")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0)
                    .clamp(0, 4) as usize;
                let c = chart
                    .get("chart_const")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(0.0);
                self.ratings[difficulty] = (c * 10.0).round() as i64;
            }
        }
        Ok(())
    }

    pub async fn select_exists(&self, conn: Conn<'_>) -> ArcResult<bool> {
        let r: (i64,) = sqlx::query_as("select exists(select * from chart where song_id=?)")
            .bind(&self.song_id)
            .fetch_one(&mut **conn)
            .await?;
        Ok(r.0 == 1)
    }

    pub async fn select(&mut self, conn: Conn<'_>) -> ArcResult<()> {
        let row: Option<(String, Option<String>, i64, i64, i64, i64, i64)> =
            sqlx::query_as("select * from chart where song_id=?")
                .bind(&self.song_id)
                .fetch_optional(&mut **conn)
                .await?;
        match row {
            Some(r) => {
                self.from_list(&r);
                Ok(())
            }
            None => Err(ArcError::no_data(format!(
                "The song `{}` does not exist.",
                self.song_id
            ))),
        }
    }

    pub async fn insert(&self, conn: Conn<'_>) -> ArcResult<()> {
        sqlx::query("insert into chart values (?,?,?,?,?,?,?)")
            .bind(&self.song_id)
            .bind(&self.name)
            .bind(self.ratings[0])
            .bind(self.ratings[1])
            .bind(self.ratings[2])
            .bind(self.ratings[3])
            .bind(self.ratings[4])
            .execute(&mut **conn)
            .await?;
        Ok(())
    }

    pub async fn update(&self, conn: Conn<'_>) -> ArcResult<()> {
        sqlx::query(
            "update chart set name=?, rating_pst=?, rating_prs=?, rating_ftr=?, rating_byn=?, rating_etr=? where song_id=?",
        )
        .bind(&self.name)
        .bind(self.ratings[0])
        .bind(self.ratings[1])
        .bind(self.ratings[2])
        .bind(self.ratings[3])
        .bind(self.ratings[4])
        .bind(&self.song_id)
        .execute(&mut **conn)
        .await?;
        Ok(())
    }

    pub async fn delete(&self, conn: Conn<'_>) -> ArcResult<()> {
        sqlx::query("delete from chart where song_id=?")
            .bind(&self.song_id)
            .execute(&mut **conn)
            .await?;
        Ok(())
    }
}
