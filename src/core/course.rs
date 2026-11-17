//! Courses, ported from core/course.py.

use serde_json::{json, Map as JsonMap, Value};
use sqlx::{MySql, Transaction};

use crate::error::{ArcError, ArcResult};

use super::item::Item;
use super::score::Score;
use super::user::UserInfo;

pub type Conn<'a> = &'a mut Transaction<'static, MySql>;

#[derive(Debug, Clone, Default)]
pub struct CourseChart {
    pub song_id: String,
    pub difficulty: i64,
    pub flag_as_hidden: bool,
}

impl CourseChart {
    pub fn from_dict(d: &Value) -> Self {
        Self {
            song_id: d
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            difficulty: d.get("difficulty").and_then(|v| v.as_i64()).unwrap_or(0),
            flag_as_hidden: d
                .get("flag_as_hidden")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
        }
    }

    pub fn to_dict(&self) -> Value {
        json!({
            "id": self.song_id,
            "difficulty": self.difficulty,
            "flag_as_hidden": self.flag_as_hidden,
        })
    }

    pub async fn insert_course_chart(
        &self,
        conn: Conn<'_>,
        course_id: &str,
        song_index: i64,
    ) -> ArcResult<()> {
        sqlx::query("insert into course_chart values (?,?,?,?,?)")
            .bind(course_id)
            .bind(&self.song_id)
            .bind(self.difficulty)
            .bind(if self.flag_as_hidden { 1 } else { 0 })
            .bind(song_index)
            .execute(&mut **conn)
            .await?;
        Ok(())
    }
}

#[derive(Debug, Clone, Default)]
pub struct Course {
    pub course_id: String,
    pub course_name: String,
    pub dan_name: String,
    pub style: i64,
    pub gauge_requirement: String,
    pub flag_as_hidden_when_requirements_not_met: bool,
    pub can_start: bool,

    pub requirements: Vec<String>,
    pub charts: Vec<Option<CourseChart>>,
    pub items: Vec<Item>,
}

impl Course {
    pub fn to_dict(&self) -> Value {
        json!({
            "course_id": self.course_id,
            "course_name": self.course_name,
            "dan_name": self.dan_name,
            "style": self.style,
            "gauge_requirement": self.gauge_requirement,
            "flag_as_hidden_when_requirements_not_met": self.flag_as_hidden_when_requirements_not_met,
            "can_start": self.can_start,
            "requirements": self.requirements.iter().map(|x| json!({"value": x, "type": "course"})).collect::<Vec<_>>(),
            "songs": self.charts.iter().map(|c| match c {
                Some(chart) => chart.to_dict(),
                None => Value::Null,
            }).collect::<Vec<_>>(),
            "rewards": self.items.iter().map(|i| i.item_id.clone() + "").collect::<Vec<_>>(),
        })
    }

    pub fn from_dict(d: &Value) -> ArcResult<Self> {
        let mut c = Course {
            course_id: d
                .get("course_id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| ArcError::input("course_id is required"))?
                .to_string(),
            course_name: d
                .get("course_name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            dan_name: d
                .get("dan_name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            style: d.get("style").and_then(|v| v.as_i64()).unwrap_or(1),
            gauge_requirement: d
                .get("gauge_requirement")
                .and_then(|v| v.as_str())
                .unwrap_or("default")
                .to_string(),
            flag_as_hidden_when_requirements_not_met: d
                .get("flag_as_hidden_when_requirements_not_met")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
            can_start: d.get("can_start").and_then(|v| v.as_bool()).unwrap_or(true),
            requirements: d
                .get("requirements")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.get("value").and_then(|v| v.as_str()).map(str::to_string))
                        .collect()
                })
                .unwrap_or_default(),
            charts: Vec::new(),
            items: Vec::new(),
        };
        if let Some(songs) = d.get("songs").and_then(|v| v.as_array()) {
            c.charts = songs
                .iter()
                .map(|s| Some(CourseChart::from_dict(s)))
                .collect();
        }
        if let Some(rewards) = d.get("rewards").and_then(|v| v.as_array()) {
            for r in rewards {
                if let Some(s) = r.as_str() {
                    c.items.push(Item::from_str(s)?);
                }
            }
        }
        Ok(c)
    }

    pub fn from_row(
        row: &(
            String,
            Option<String>,
            Option<String>,
            Option<i64>,
            Option<String>,
            Option<i64>,
            Option<i64>,
        ),
    ) -> Self {
        Self {
            course_id: row.0.clone(),
            course_name: row.1.clone().unwrap_or_default(),
            dan_name: row.2.clone().unwrap_or_default(),
            style: row.3.unwrap_or(1),
            gauge_requirement: row
                .4
                .clone()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "default".into()),
            flag_as_hidden_when_requirements_not_met: row.5.unwrap_or(0) == 1,
            can_start: row.6.unwrap_or(0) == 1,
            ..Default::default()
        }
    }

    pub async fn select_course(&mut self, conn: Conn<'_>) -> ArcResult<()> {
        let row: Option<(
            String,
            Option<String>,
            Option<String>,
            Option<i64>,
            Option<String>,
            Option<i64>,
            Option<i64>,
        )> = sqlx::query_as("select * from course where course_id = ?")
            .bind(&self.course_id)
            .fetch_optional(&mut **conn)
            .await?;
        let row = row.ok_or_else(|| {
            ArcError::no_data(format!("The course `{}` is not found.", self.course_id))
        })?;
        let parsed = Self::from_row(&row);
        self.course_name = parsed.course_name;
        self.dan_name = parsed.dan_name;
        self.style = parsed.style;
        self.gauge_requirement = parsed.gauge_requirement;
        self.flag_as_hidden_when_requirements_not_met =
            parsed.flag_as_hidden_when_requirements_not_met;
        self.can_start = parsed.can_start;
        Ok(())
    }

    pub async fn select_course_chart(&mut self, conn: Conn<'_>) -> ArcResult<()> {
        let rows: Vec<(String, String, i64, i64, i64)> =
            sqlx::query_as("select * from course_chart where course_id = ?")
                .bind(&self.course_id)
                .fetch_all(&mut **conn)
                .await?;
        let mut charts: Vec<Option<CourseChart>> = vec![None, None, None, None];
        for (_, song_id, difficulty, hidden, index) in rows {
            let idx = index.clamp(0, 3) as usize;
            charts[idx] = Some(CourseChart {
                song_id,
                difficulty,
                flag_as_hidden: hidden == 1,
            });
        }
        self.charts = charts;
        Ok(())
    }

    pub async fn select_course_requirement(&mut self, conn: Conn<'_>) -> ArcResult<()> {
        let rows: Vec<(String,)> =
            sqlx::query_as("select required_id from course_requirement where course_id = ?")
                .bind(&self.course_id)
                .fetch_all(&mut **conn)
                .await?;
        self.requirements = rows.into_iter().map(|r| r.0).collect();
        Ok(())
    }

    pub async fn select_course_item(&mut self, conn: Conn<'_>) -> ArcResult<()> {
        let rows: Vec<(String, String, String, Option<i64>)> =
            sqlx::query_as("select * from course_item where course_id = ?")
                .bind(&self.course_id)
                .fetch_all(&mut **conn)
                .await?;
        self.items = rows
            .into_iter()
            .map(|(_, item_id, item_type, amount)| {
                Ok(Item {
                    item_type: super::item::ItemType::from_str(&item_type)?,
                    item_id,
                    amount: amount.unwrap_or(1),
                    is_available: true,
                })
            })
            .collect::<ArcResult<Vec<_>>>()?;
        Ok(())
    }

    pub async fn insert_all(&self, conn: Conn<'_>) -> ArcResult<()> {
        sqlx::query("insert into course values (?,?,?,?,?,?,?)")
            .bind(&self.course_id)
            .bind(&self.course_name)
            .bind(&self.dan_name)
            .bind(self.style)
            .bind(&self.gauge_requirement)
            .bind(if self.flag_as_hidden_when_requirements_not_met {
                1
            } else {
                0
            })
            .bind(if self.can_start { 1 } else { 0 })
            .execute(&mut **conn)
            .await?;
        for i in &self.items {
            sqlx::query("insert into course_item values (?,?,?,?)")
                .bind(&self.course_id)
                .bind(&i.item_id)
                .bind(i.item_type.as_str())
                .bind(i.amount)
                .execute(&mut **conn)
                .await?;
        }
        for (idx, chart) in self.charts.iter().enumerate() {
            if let Some(chart) = chart {
                chart
                    .insert_course_chart(conn, &self.course_id, idx as i64)
                    .await?;
            }
        }
        for req in &self.requirements {
            sqlx::query("insert into course_requirement values (?,?)")
                .bind(&self.course_id)
                .bind(req)
                .execute(&mut **conn)
                .await?;
        }
        Ok(())
    }
}

/// Used by database init: insert one course from courses.json.
pub async fn insert_course_from_dict(conn: Conn<'_>, d: &Value) -> ArcResult<()> {
    let c = Course::from_dict(d)?;
    c.insert_all(conn).await
}

// ============================ UserCourse ============================

#[derive(Debug, Clone, Default)]
pub struct UserCourse {
    pub course: Course,
    pub user_id: i64,
    pub high_score: i64,
    pub best_clear_type: i64,
}

impl UserCourse {
    pub fn is_completed(&self) -> bool {
        self.best_clear_type != 0
    }

    pub async fn select_user_course(&mut self, conn: Conn<'_>) -> ArcResult<()> {
        let row: Option<(i64, i64, Option<i64>, Option<i64>)> =
            sqlx::query_as("select * from user_course where user_id = ? and course_id = ?")
                .bind(self.user_id)
                .bind(&self.course.course_id)
                .fetch_optional(&mut **conn)
                .await?;
        match row {
            Some((_, _, high, clear)) => {
                self.high_score = high.unwrap_or(0);
                self.best_clear_type = clear.unwrap_or(0);
            }
            None => {
                self.high_score = 0;
                self.best_clear_type = 0;
            }
        }
        Ok(())
    }

    pub async fn insert_or_update_user_course(&self, conn: Conn<'_>) -> ArcResult<()> {
        sqlx::query("replace into user_course values (?,?,?,?)")
            .bind(self.user_id)
            .bind(&self.course.course_id)
            .bind(self.high_score)
            .bind(self.best_clear_type)
            .execute(&mut **conn)
            .await?;
        Ok(())
    }

    pub fn to_dict(&self) -> Value {
        let mut r = self.course.to_dict();
        r["is_completed"] = json!(self.is_completed());
        r["high_score"] = json!(self.high_score);
        r["best_clear_type"] = json!(self.best_clear_type);
        r
    }
}

pub struct UserCourseList;

impl UserCourseList {
    pub async fn select_all(conn: Conn<'_>, user_id: i64) -> ArcResult<Vec<UserCourse>> {
        let rows: Vec<(
            String,
            Option<String>,
            Option<String>,
            Option<i64>,
            Option<String>,
            Option<i64>,
            Option<i64>,
        )> = sqlx::query_as("select * from course")
            .fetch_all(&mut **conn)
            .await?;
        let mut courses = Vec::new();
        for row in rows {
            let mut uc = UserCourse {
                course: Course::from_row(&row),
                user_id,
                ..Default::default()
            };
            uc.select_user_course(conn).await?;
            uc.course.select_course_chart(conn).await?;
            uc.course.select_course_item(conn).await?;
            uc.course.select_course_requirement(conn).await?;
            courses.push(uc);
        }
        Ok(courses)
    }

    pub fn to_dict_list(courses: &[UserCourse]) -> Vec<Value> {
        let completed: Vec<String> = courses
            .iter()
            .filter(|c| c.is_completed())
            .map(|c| c.course.course_id.clone())
            .collect();
        courses
            .iter()
            .map(|c| {
                let mut d = c.to_dict();
                if let Some(reqs) = d.get_mut("requirements").and_then(|v| v.as_array_mut()) {
                    for req in reqs {
                        if let Some(value) = req.get("value").and_then(|v| v.as_str()) {
                            if completed.iter().any(|c| c == value) {
                                req["is_fullfilled"] = json!(true);
                            }
                        }
                    }
                }
                d
            })
            .collect()
    }
}

// ============================ CoursePlay ============================

#[derive(Debug, Clone, Default)]
pub struct CoursePlay {
    pub course_id: String,
    pub user_id: i64,
    pub score: i64,
    pub clear_type: i64,
    /// items/rewards are loaded lazily when to_dict is called
    pub items: Vec<Item>,
    pub course_name: String,
    pub dan_name: String,
    pub high_score: i64,
    pub best_clear_type: i64,
}

impl CoursePlay {
    pub fn new(user_id: i64, course_id: String) -> Self {
        Self {
            course_id,
            user_id,
            clear_type: 3,
            ..Default::default()
        }
    }

    /// CoursePlay.to_dict (needs user stamina + banners; banners passed in).
    pub fn to_dict(&self, user: &UserInfo, course_banners: &[String]) -> Value {
        let mut r = JsonMap::new();
        r.insert(
            "rewards".into(),
            json!(self
                .items
                .iter()
                .map(|i| i.to_dict(false, true))
                .collect::<Vec<_>>()),
        );
        r.insert("current_stamina".into(), json!(user.stamina.stamina()));
        r.insert("max_stamina_ts".into(), json!(user.stamina.max_stamina_ts));
        r.insert("user_course_banners".into(), json!(course_banners));
        Value::Object(r)
    }

    /// CoursePlay.update — called after each course song upload.
    pub async fn update(
        &mut self,
        conn: Conn<'_>,
        user: &mut UserInfo,
        up: &mut super::score::UserPlay,
    ) -> ArcResult<()> {
        self.select_user_course(conn).await?;

        self.score += up.score.score.unwrap_or(0);

        let mut flag = false;
        if self.score > self.high_score {
            self.high_score = self.score;
            flag = true;
        }

        if up.score.health.unwrap_or(0) < 0 {
            // player died
            up.course_play_state = Some(5);
            self.score = 0;
            self.clear_type = 0;
            up.update_play_state_for_course(conn).await?;
            if flag {
                self.insert_or_update_user_course(conn).await?;
            }
            return Ok(());
        }

        up.course_play_state = Some(up.course_play_state.unwrap_or(0) + 1);

        if Score::get_song_state(self.clear_type)
            > Score::get_song_state(up.score.clear_type.unwrap_or(0))
        {
            self.clear_type = up.score.clear_type.unwrap_or(0);
        }
        up.update_play_state_for_course(conn).await?;

        if up.course_play_state == Some(4) {
            user.select_user_about_stamina(conn).await?;
            if !self.is_completed() {
                self.select_course_item(conn).await?;
                let items = self.items.clone();
                for i in items {
                    i.user_claim(conn, user.user_id).await?;
                }
            }
            if Score::get_song_state(self.clear_type) > Score::get_song_state(self.best_clear_type)
            {
                self.best_clear_type = self.clear_type;
                flag = true;
            }
        }

        if flag {
            self.insert_or_update_user_course(conn).await?;
        }
        Ok(())
    }

    pub fn is_completed(&self) -> bool {
        self.best_clear_type != 0
    }

    async fn select_course_item(&mut self, conn: Conn<'_>) -> ArcResult<()> {
        let rows: Vec<(String, String, String, Option<i64>)> =
            sqlx::query_as("select * from course_item where course_id = ?")
                .bind(&self.course_id)
                .fetch_all(&mut **conn)
                .await?;
        self.items = rows
            .into_iter()
            .map(|(_, item_id, item_type, amount)| {
                Ok(Item {
                    item_type: super::item::ItemType::from_str(&item_type)?,
                    item_id,
                    amount: amount.unwrap_or(1),
                    is_available: true,
                })
            })
            .collect::<ArcResult<Vec<_>>>()?;
        Ok(())
    }

    async fn select_user_course(&mut self, conn: Conn<'_>) -> ArcResult<()> {
        let row: Option<(i64, i64, Option<i64>, Option<i64>)> =
            sqlx::query_as("select * from user_course where user_id = ? and course_id = ?")
                .bind(self.user_id)
                .bind(&self.course_id)
                .fetch_optional(&mut **conn)
                .await?;
        match row {
            Some((_, _, high, clear)) => {
                self.high_score = high.unwrap_or(0);
                self.best_clear_type = clear.unwrap_or(0);
            }
            None => {
                self.high_score = 0;
                self.best_clear_type = 0;
            }
        }
        Ok(())
    }

    async fn insert_or_update_user_course(&self, conn: Conn<'_>) -> ArcResult<()> {
        sqlx::query("replace into user_course values (?,?,?,?)")
            .bind(self.user_id)
            .bind(&self.course_id)
            .bind(self.high_score)
            .bind(self.best_clear_type)
            .execute(&mut **conn)
            .await?;
        Ok(())
    }
}
