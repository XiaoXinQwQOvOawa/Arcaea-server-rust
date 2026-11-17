//! Character / UserCharacter, ported from core/character.py.

use serde_json::{json, Map, Value};
use sqlx::{MySql, Transaction};

use crate::constant::CORE_EXP;
use crate::db::kv::UserKVTable;
use crate::error::{ArcError, ArcResult};
use crate::util::now_millis;

use super::item::{Item, ItemType};
use super::user::{user_full_unlock, FullUnlockFeature};

pub type Conn<'a> = &'a mut Transaction<'static, MySql>;

#[derive(Debug, sqlx::FromRow)]
struct CharacterRow {
    character_id: i64,
    name: Option<String>,
    max_level: Option<i64>,
    frag1: Option<f64>,
    prog1: Option<f64>,
    overdrive1: Option<f64>,
    frag20: Option<f64>,
    prog20: Option<f64>,
    overdrive20: Option<f64>,
    frag30: Option<f64>,
    prog30: Option<f64>,
    overdrive30: Option<f64>,
    skill_id: Option<String>,
    skill_unlock_level: Option<i64>,
    skill_requires_uncap: Option<i64>,
    skill_id_uncap: Option<String>,
    char_type: Option<i64>,
    is_uncapped: Option<i64>,
}

#[derive(Debug, sqlx::FromRow)]
struct UserCharacterRow {
    user_id: i64,
    character_id: i64,
    level: Option<i64>,
    exp: Option<f64>,
    is_uncapped: Option<i64>,
    is_uncapped_override: Option<i64>,
    skill_flag: Option<i64>,
    name: Option<String>,
    max_level: Option<i64>,
    frag1: Option<f64>,
    prog1: Option<f64>,
    overdrive1: Option<f64>,
    frag20: Option<f64>,
    prog20: Option<f64>,
    overdrive20: Option<f64>,
    frag30: Option<f64>,
    prog30: Option<f64>,
    overdrive30: Option<f64>,
    skill_id: Option<String>,
    skill_unlock_level: Option<i64>,
    skill_requires_uncap: Option<i64>,
    skill_id_uncap: Option<String>,
    char_type: Option<i64>,
}

fn calc_char_value_20(level: i64, value_1: f64, value_20: f64) -> f64 {
    if level <= 10 {
        0.00058317539 * (level - 1).pow(3) as f64 * (value_20 - value_1) + value_1
    } else {
        -0.00058317539 * (20 - level).pow(3) as f64 * (value_20 - value_1) + value_20
    }
}

fn calc_char_value_30(level: i64, stata: f64, statb: f64) -> f64 {
    (level - 20) as f64 * (statb - stata) / (30.0 - 20.0) + stata
}

#[derive(Debug, Clone, Default)]
pub struct CharacterCore {
    pub character_id: i64,
    pub name: String,
    pub char_type: i64,
    pub is_uncapped: bool,
    pub is_uncapped_override: bool,
    pub skill_id: Option<String>,
    pub skill_id_uncap: Option<String>,
    pub skill_unlock_level: i64,
    pub skill_requires_uncap: bool,
    pub max_level: i64,
    pub level: i64,
    pub exp: f64,
    pub skill_flag: bool,
    pub fatalis_is_limited: bool,
    // frag/prog/overdrive parameters
    pub frag: [f64; 3], // start, mid, end
    pub prog: [f64; 3],
    pub overdrive: [f64; 3],
    pub addition_prog: f64,
    pub addition_overdrive: f64,
    pub uncap_cores: Vec<Item>,
    pub voice: Option<Vec<i64>>,
}

/// The level-exp property (Constant.LEVEL_STEPS lookup).
pub fn level_exp(level: i64) -> i64 {
    crate::constant::level_steps()
        .get(&level)
        .copied()
        .unwrap_or(0)
}

impl CharacterCore {
    pub fn new(character_id: i64) -> Self {
        Self {
            character_id,
            ..Default::default()
        }
    }

    fn value_at(&self, which: usize) -> f64 {
        let (level, arr) = (self.level, [&self.frag, &self.prog, &self.overdrive][which]);
        let (start, mid, end) = (arr[0], arr[1], arr[2]);
        let addition = match which {
            1 => self.addition_prog,
            2 => self.addition_overdrive,
            _ => 0.0,
        };
        if (1..=20).contains(&level) {
            calc_char_value_20(level, start, mid) + addition
        } else if level > 20 && level <= self.max_level {
            calc_char_value_30(level, mid, end) + addition
        } else {
            0.0
        }
    }

    pub fn frag_value(&self) -> f64 {
        self.value_at(0)
    }
    pub fn prog_value(&self) -> f64 {
        self.value_at(1)
    }
    pub fn overdrive_value(&self) -> f64 {
        self.value_at(2)
    }

    /// Skill.skill_id_displayed for UserCharacter.
    pub fn skill_id_displayed(&self) -> Option<String> {
        let uncapped_displayed = if self.is_uncapped_override {
            false
        } else {
            self.is_uncapped
        };
        if uncapped_displayed {
            if let Some(u) = &self.skill_id_uncap {
                if !u.is_empty() {
                    return Some(u.clone());
                }
            }
        }
        if let Some(s) = &self.skill_id {
            if !s.is_empty() && self.level >= self.skill_unlock_level {
                return Some(s.clone());
            }
        }
        None
    }

    pub fn is_base_character(&self) -> bool {
        self.character_id == 1
    }

    /// Character.to_dict (API format).
    pub fn to_dict(&self, has_cores: bool) -> Value {
        let mut r = Map::new();
        r.insert("character_id".into(), json!(self.character_id));
        r.insert("name".into(), json!(self.name));
        r.insert("char_type".into(), json!(self.char_type));
        r.insert("is_uncapped".into(), json!(self.is_uncapped));
        r.insert("max_level".into(), json!(self.max_level));
        r.insert("skill_id".into(), json!(self.skill_id));
        r.insert("skill_unlock_level".into(), json!(self.skill_unlock_level));
        r.insert(
            "skill_requires_uncap".into(),
            json!(self.skill_requires_uncap),
        );
        r.insert("skill_id_uncap".into(), json!(self.skill_id_uncap));
        r.insert("frag1".into(), json!(self.frag[0]));
        r.insert("frag20".into(), json!(self.frag[1]));
        r.insert("frag30".into(), json!(self.frag[2]));
        r.insert("prog1".into(), json!(self.prog[0]));
        r.insert("prog20".into(), json!(self.prog[1]));
        r.insert("prog30".into(), json!(self.prog[2]));
        r.insert("overdrive1".into(), json!(self.overdrive[0]));
        r.insert("overdrive20".into(), json!(self.overdrive[1]));
        r.insert("overdrive30".into(), json!(self.overdrive[2]));
        let mut v = Value::Object(r);
        if has_cores {
            v["uncap_cores"] = json!(self
                .uncap_cores
                .iter()
                .map(|c| json!({"core_type": c.item_id, "amount": c.amount}))
                .collect::<Vec<_>>());
        }
        v
    }

    /// UserCharacter.to_dict (game format).
    pub fn to_game_dict(&mut self) -> Value {
        let mut r = Map::new();
        r.insert("base_character".into(), json!(self.is_base_character()));
        r.insert(
            "is_uncapped_override".into(),
            json!(self.is_uncapped_override),
        );
        r.insert("is_uncapped".into(), json!(self.is_uncapped));
        r.insert(
            "uncap_cores".into(),
            json!(self
                .uncap_cores
                .iter()
                .map(|c| json!({"core_type": c.item_id, "amount": c.amount}))
                .collect::<Vec<_>>()),
        );
        r.insert("char_type".into(), json!(self.char_type));
        r.insert("skill_id_uncap".into(), json!(self.skill_id_uncap));
        r.insert(
            "skill_requires_uncap".into(),
            json!(self.skill_requires_uncap),
        );
        r.insert("skill_unlock_level".into(), json!(self.skill_unlock_level));
        r.insert("skill_id".into(), json!(self.skill_id));
        r.insert("overdrive".into(), json!(self.overdrive_value()));
        r.insert("prog".into(), json!(self.prog_value()));
        r.insert("frag".into(), json!(self.frag_value()));
        r.insert("level_exp".into(), json!(level_exp(self.level)));
        r.insert("exp".into(), json!(self.exp));
        r.insert("level".into(), json!(self.level));
        r.insert("name".into(), json!(self.name));
        r.insert("character_id".into(), json!(self.character_id));
        if let Some(voice) = &self.voice {
            r.insert("voice".into(), json!(voice));
        }
        if self.character_id == 55 {
            r.insert("fatalis_is_limited".into(), json!(self.fatalis_is_limited));
        }
        if [1, 6, 7, 17, 18, 24, 32, 35, 52].contains(&self.character_id) {
            r.insert("base_character_id".into(), json!(1));
        }
        if self.skill_id_displayed().as_deref() == Some("skill_maya") {
            r.insert(
                "skill_state".into(),
                json!(if self.skill_flag {
                    "add_random"
                } else {
                    "remove_random"
                }),
            );
        }
        Value::Object(r)
    }

    /// Character.select: read from characters table.
    pub async fn select(&mut self, conn: Conn<'_>) -> ArcResult<()> {
        let row: Option<CharacterRow> =
            sqlx::query_as("select * from characters where character_id = ?")
                .bind(self.character_id)
                .fetch_optional(&mut **conn)
                .await?;
        let row = row.ok_or_else(|| {
            ArcError::no_data(format!("No such character: {}", self.character_id)).api(-130)
        })?;
        self.fill_from_characters_row(&row);
        Ok(())
    }

    fn fill_from_characters_row(&mut self, row: &CharacterRow) {
        self.character_id = row.character_id;
        self.name = row.name.clone().unwrap_or_default();
        self.max_level = row.max_level.unwrap_or(20);
        self.frag = [
            row.frag1.unwrap_or(0.0),
            row.frag20.unwrap_or(0.0),
            row.frag30.unwrap_or(0.0),
        ];
        self.prog = [
            row.prog1.unwrap_or(0.0),
            row.prog20.unwrap_or(0.0),
            row.prog30.unwrap_or(0.0),
        ];
        self.overdrive = [
            row.overdrive1.unwrap_or(0.0),
            row.overdrive20.unwrap_or(0.0),
            row.overdrive30.unwrap_or(0.0),
        ];
        self.skill_id = row.skill_id.clone();
        self.skill_unlock_level = row.skill_unlock_level.unwrap_or(0);
        self.skill_requires_uncap = row.skill_requires_uncap.unwrap_or(0) == 1;
        self.skill_id_uncap = row.skill_id_uncap.clone();
        self.char_type = row.char_type.unwrap_or(0);
        self.is_uncapped = row.is_uncapped.unwrap_or(0) == 1;
    }

    pub async fn update(&self, conn: Conn<'_>) -> ArcResult<()> {
        sqlx::query(
            "update characters set name = ?, max_level = ?, frag1 = ?, frag20 = ?, frag30 = ?, prog1 = ?, prog20 = ?, prog30 = ?, overdrive1 = ?, overdrive20 = ?, overdrive30 = ?, skill_id = ?, skill_unlock_level = ?, skill_requires_uncap = ?, skill_id_uncap = ?, char_type = ?, is_uncapped = ? where character_id = ?",
        )
        .bind(&self.name)
        .bind(self.max_level)
        .bind(self.frag[0])
        .bind(self.frag[1])
        .bind(self.frag[2])
        .bind(self.prog[0])
        .bind(self.prog[1])
        .bind(self.prog[2])
        .bind(self.overdrive[0])
        .bind(self.overdrive[1])
        .bind(self.overdrive[2])
        .bind(&self.skill_id)
        .bind(self.skill_unlock_level)
        .bind(if self.skill_requires_uncap { 1 } else { 0 })
        .bind(&self.skill_id_uncap)
        .bind(self.char_type)
        .bind(if self.is_uncapped { 1 } else { 0 })
        .bind(self.character_id)
        .execute(&mut **conn)
        .await?;
        Ok(())
    }

    /// Character.select_character_core
    pub async fn select_character_core(&mut self, conn: Conn<'_>) -> ArcResult<()> {
        let rows: Vec<(String, i64)> = sqlx::query_as(
            "select item_id, amount from char_item where character_id = ? and type='core'",
        )
        .bind(self.character_id)
        .fetch_all(&mut **conn)
        .await?;
        if !rows.is_empty() {
            self.uncap_cores = rows
                .into_iter()
                .map(|(id, amount)| Item {
                    item_type: ItemType::Core,
                    item_id: id,
                    amount,
                    is_available: true,
                })
                .collect();
        }
        Ok(())
    }

    /// UserCharacter.select_character_uncap_condition.
    pub async fn select_uncap_condition(
        &mut self,
        conn: Conn<'_>,
        user_id: i64,
        full_unlock_character: bool,
    ) -> ArcResult<()> {
        let table = if full_unlock_character {
            "user_char_full"
        } else {
            "user_char"
        };
        let __sql1 = format!(
            "select is_uncapped, is_uncapped_override from {table} where user_id = ? and character_id = ?"
        );
        let row: Option<(i64, i64)> = sqlx::query_as(&__sql1)
            .bind(user_id)
            .bind(self.character_id)
            .fetch_optional(&mut **conn)
            .await?;
        match row {
            Some((a, b)) => {
                self.is_uncapped = a == 1;
                self.is_uncapped_override = b == 1;
            }
            None => {
                self.is_uncapped = false;
                self.is_uncapped_override = false;
            }
        }
        Ok(())
    }

    /// UserCharacter.select_character_info.
    pub async fn select_character_info(
        &mut self,
        conn: Conn<'_>,
        user_id: i64,
        full_unlock_character: bool,
    ) -> ArcResult<()> {
        let table = if full_unlock_character {
            "user_char_full"
        } else {
            "user_char"
        };
        let __sql2 = format!(
            "select a.user_id, a.character_id, a.level, a.exp, a.is_uncapped, a.is_uncapped_override, a.skill_flag,
                    b.name, b.max_level,
                    b.frag1, b.prog1, b.overdrive1, b.frag20, b.prog20, b.overdrive20,
                    b.frag30, b.prog30, b.overdrive30,
                    b.skill_id, b.skill_unlock_level, b.skill_requires_uncap, b.skill_id_uncap, b.char_type
             from {table} a, characters b
             where a.user_id=? and a.character_id=b.character_id and a.character_id=?"
        );
        let row: Option<UserCharacterRow> = sqlx::query_as(&__sql2)
            .bind(user_id)
            .bind(self.character_id)
            .fetch_optional(&mut **conn)
            .await?;

        let y =
            row.ok_or_else(|| ArcError::no_data("The character of the user does not exist."))?;

        self.name = y.name.clone().unwrap_or_default();
        self.char_type = y.char_type.unwrap_or(0);
        self.is_uncapped = y.is_uncapped.unwrap_or(0) == 1;
        self.is_uncapped_override = y.is_uncapped_override.unwrap_or(0) == 1;
        self.level = y.level.unwrap_or(1);
        self.exp = y.exp.unwrap_or(0.0);
        self.max_level = y.max_level.unwrap_or(20);
        self.frag = [
            y.frag1.unwrap_or(0.0),
            y.frag20.unwrap_or(0.0),
            y.frag30.unwrap_or(0.0),
        ];
        self.prog = [
            y.prog1.unwrap_or(0.0),
            y.prog20.unwrap_or(0.0),
            y.prog30.unwrap_or(0.0),
        ];
        self.overdrive = [
            y.overdrive1.unwrap_or(0.0),
            y.overdrive20.unwrap_or(0.0),
            y.overdrive30.unwrap_or(0.0),
        ];
        self.skill_id = y.skill_id.clone();
        self.skill_id_uncap = y.skill_id_uncap.clone();
        self.skill_unlock_level = y.skill_unlock_level.unwrap_or(0);
        self.skill_requires_uncap = y.skill_requires_uncap.unwrap_or(0) == 1;
        self.skill_flag = y.skill_flag.unwrap_or(0) == 1;

        self.voice = if self.character_id == 21 || self.character_id == 46 {
            Some(vec![0, 1, 2, 3, 100, 1000, 1001])
        } else {
            None
        };

        if self.character_id == 55 {
            // fatalis: prog & overdrive += total steps / 30
            let addition = if full_unlock_character {
                self.fatalis_is_limited = true;
                crate::constant::FATALIS_MAX_VALUE
            } else {
                let mut kvd = UserKVTable::new(conn, user_id, "world");
                let steps: i64 = kvd
                    .get("total_step_count", 0)
                    .await?
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0);
                let a = steps as f64 / 30.0;
                if a >= crate::constant::FATALIS_MAX_VALUE {
                    self.fatalis_is_limited = true;
                    crate::constant::FATALIS_MAX_VALUE
                } else {
                    a
                }
            };
            self.addition_prog = addition;
            self.addition_overdrive = addition;
        }

        self.select_character_core(conn).await?;
        Ok(())
    }

    /// UserCharacter.change_uncap_override.
    pub async fn change_uncap_override(
        &mut self,
        conn: Conn<'_>,
        user_id: i64,
        full_unlock_character: bool,
    ) -> ArcResult<()> {
        let table = if full_unlock_character {
            "user_char_full"
        } else {
            "user_char"
        };
        let __sql3 = format!(
            "select is_uncapped, is_uncapped_override from {table} where user_id = ? and character_id = ?"
        );
        let row: Option<(i64, i64)> = sqlx::query_as(&__sql3)
            .bind(user_id)
            .bind(self.character_id)
            .fetch_optional(&mut **conn)
            .await?;
        let (is_uncapped, is_override) = row.ok_or_else(|| ArcError::new("Unknown Error"))?;
        if is_uncapped == 0 {
            return Err(ArcError::new("Unknown Error"));
        }
        let new_override = if is_override == 0 { 1 } else { 0 };
        sqlx::query("update user set is_char_uncapped_override = ? where user_id = ?")
            .bind(new_override)
            .bind(user_id)
            .execute(&mut **conn)
            .await?;
        let __sql4 = format!(
            "update {table} set is_uncapped_override = ? where user_id = ? and character_id = ?"
        );
        sqlx::query(&__sql4)
            .bind(new_override)
            .bind(user_id)
            .bind(self.character_id)
            .execute(&mut **conn)
            .await?;
        self.is_uncapped_override = new_override == 1;
        Ok(())
    }

    /// UserCharacter.character_uncap.
    pub async fn character_uncap(
        &mut self,
        conn: Conn<'_>,
        user_id: i64,
        full_unlock_character: bool,
    ) -> ArcResult<()> {
        if full_unlock_character {
            return Err(ArcError::new("All characters are available."));
        }
        if self.uncap_cores.is_empty() {
            self.select_character_core(conn).await?;
        }
        if self.is_uncapped {
            return Err(ArcError::new("The character has been uncapped."));
        }

        for core in &self.uncap_cores {
            let row: Option<(i64,)> = sqlx::query_as(
                "select amount from user_item where user_id=? and item_id=? and type='core'",
            )
            .bind(user_id)
            .bind(&core.item_id)
            .fetch_optional(&mut **conn)
            .await?;
            let owned = row.map(|r| r.0).unwrap_or(0);
            if core.amount > 0 && core.amount > owned {
                return Err(ArcError::item_not_enough("The cores are not enough."));
            }
        }

        for core in &self.uncap_cores {
            let negative = Item {
                amount: -core.amount,
                ..core.clone()
            };
            negative.user_claim(conn, user_id).await?;
        }

        sqlx::query(
            "update user_char set is_uncapped=1, is_uncapped_override=0 where user_id=? and character_id=?",
        )
        .bind(user_id)
        .bind(self.character_id)
        .execute(&mut **conn)
        .await?;

        self.is_uncapped = true;
        self.is_uncapped_override = false;
        Ok(())
    }

    /// UserCharacter.upgrade.
    pub async fn upgrade(
        &mut self,
        conn: Conn<'_>,
        user_id: i64,
        full_unlock_character: bool,
        exp_addition: f64,
    ) -> ArcResult<()> {
        if exp_addition == 0.0 {
            return Ok(());
        }
        if full_unlock_character {
            return Err(ArcError::new("All characters are available."));
        }
        let row: Option<(i64,)> =
            sqlx::query_as("select is_uncapped from user_char where user_id=? and character_id=?")
                .bind(user_id)
                .bind(self.character_id)
                .fetch_optional(&mut **conn)
                .await?;
        let is_uncapped = row.map(|r| r.0 == 1).unwrap_or(false);
        self.max_level = if is_uncapped { 30 } else { 20 };

        // Level.add_exp
        let steps = crate::constant::level_steps();
        let exp = self.exp + exp_addition;
        let max_exp = *steps.get(&self.max_level).unwrap_or(&25000) as f64;
        if exp >= max_exp {
            self.level = self.max_level;
            self.exp = max_exp;
        } else {
            if exp < 0.0 {
                return Err(ArcError::new("EXP value error."));
            }
            let mut new_level = 1;
            for l in 1..=self.max_level {
                if (*steps.get(&l).unwrap_or(&0) as f64) <= exp {
                    new_level = l;
                }
            }
            self.level = new_level;
            self.exp = exp;
        }

        sqlx::query("update user_char set level=?, exp=? where user_id=? and character_id=?")
            .bind(self.level)
            .bind(self.exp)
            .bind(user_id)
            .bind(self.character_id)
            .execute(&mut **conn)
            .await?;
        Ok(())
    }

    /// UserCharacter.upgrade_by_core: core.amount must be negative.
    pub async fn upgrade_by_core(
        &mut self,
        conn: Conn<'_>,
        user_id: i64,
        full_unlock_character: bool,
        core: &Item,
    ) -> ArcResult<()> {
        if core.item_id != "core_generic" {
            return Err(ArcError::new("Core type error."));
        }
        if core.amount >= 0 {
            return Err(ArcError::input(
                "The amount of `core_generic` should be negative.",
            ));
        }
        core.user_claim(conn, user_id).await?;
        self.upgrade(
            conn,
            user_id,
            full_unlock_character,
            -(core.amount) as f64 * CORE_EXP as f64,
        )
        .await
    }

    /// UserCharacter.change_skill_state (skill_maya).
    pub async fn change_skill_state(
        &mut self,
        conn: Conn<'_>,
        user_id: i64,
        full_unlock_character: bool,
    ) -> ArcResult<()> {
        let table = if full_unlock_character {
            "user_char_full"
        } else {
            "user_char"
        };
        self.skill_flag = !self.skill_flag;
        let __sql5 =
            format!("update {table} set skill_flag = ? where user_id = ? and character_id = ?");
        sqlx::query(&__sql5)
            .bind(if self.skill_flag { 1 } else { 0 })
            .bind(user_id)
            .bind(self.character_id)
            .execute(&mut **conn)
            .await?;
        Ok(())
    }
}

/// UserCharacterList.select_user_characters -> list of character ids.
pub async fn select_user_character_ids(
    conn: Conn<'_>,
    user_id: i64,
    full_unlock_character: bool,
) -> ArcResult<Vec<i64>> {
    let table = if full_unlock_character {
        "user_char_full"
    } else {
        "user_char"
    };
    if full_unlock_character {
        sqlx::query(
            "insert ignore into user_char_full select ?, character_id, max_level, case when max_level = 30 then 25000 else 10000 end, is_uncapped, 0, 0 from characters",
        )
        .bind(user_id)
        .execute(&mut **conn)
        .await?;
    }
    let __sql6 = format!("select character_id from {table} where user_id=?");
    let rows: Vec<(i64,)> = sqlx::query_as(&__sql6)
        .bind(user_id)
        .fetch_all(&mut **conn)
        .await?;
    Ok(rows.into_iter().map(|r| r.0).collect())
}

/// Ensure a user owns the selected character (UserInfo.ensure_character_owned).
pub async fn ensure_character_owned(
    conn: Conn<'_>,
    user_id: i64,
    character_list: &[i64],
    current_character_id: Option<i64>,
) -> ArcResult<i64> {
    if let Some(current) = current_character_id {
        if character_list.contains(&current) {
            return Ok(current);
        }
    }
    let fallback = if character_list.contains(&0) {
        0
    } else {
        character_list.first().copied().unwrap_or(0)
    };
    sqlx::query(
        "update user set character_id = ?, is_char_uncapped = 0, is_char_uncapped_override = 0 where user_id = ?",
    )
    .bind(fallback)
    .bind(user_id)
    .execute(&mut **conn)
    .await?;
    Ok(fallback)
}

/// owns_character helper.
pub async fn owns_character(
    conn: Conn<'_>,
    user_id: i64,
    character_id: i64,
    full_unlock_character: bool,
) -> bool {
    let r: Result<(i64,), _> = if full_unlock_character {
        sqlx::query_as("select exists(select 1 from characters where character_id = ?)")
            .bind(character_id)
            .fetch_one(&mut **conn)
            .await
    } else {
        sqlx::query_as(
            "select exists(select 1 from user_char where user_id = ? and character_id = ?)",
        )
        .bind(user_id)
        .bind(character_id)
        .fetch_one(&mut **conn)
        .await
    };
    matches!(r, Ok((1,)))
}

/// now_millis kept referenced (parity with Python file-level imports).
#[allow(dead_code)]
fn _touch() -> i64 {
    now_millis()
}

/// user_full_unlock helper re-export (avoids circular import warnings).
pub async fn _full_unlock(conn: Conn<'_>, user_id: i64, feature: FullUnlockFeature) -> bool {
    user_full_unlock(conn, user_id, feature).await
}
