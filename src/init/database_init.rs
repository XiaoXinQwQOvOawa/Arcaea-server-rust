//! Database initialization with base data, ported from core/init.py
//! (DatabaseInit). Reads arc_data.json + packs.json + singles.json + courses.json.

use serde_json::Value;
use sqlx::{MySql, Transaction};

use crate::error::{ArcError, ArcResult};

pub type Conn<'a> = &'a mut Transaction<'static, MySql>;

fn load_json(path: &std::path::Path) -> ArcResult<Value> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| ArcError::new(format!("cannot read {}: {e}", path.display())))?;
    serde_json::from_str(&text).map_err(|e| ArcError::new(format!("parse {}: {e}", path.display())))
}

/// Get an element of a json array by index as str (empty allowed).
fn arr_str(v: &Value, i: usize) -> String {
    v.get(i).and_then(|x| x.as_str()).unwrap_or("").to_string()
}

fn arr_f64(v: &Value, i: usize) -> f64 {
    v.get(i).and_then(|x| x.as_f64()).unwrap_or(0.0)
}

fn arr_i64(v: &Value, i: usize) -> i64 {
    v.get(i).and_then(|x| x.as_i64()).unwrap_or(0)
}

pub async fn init_database_data(tx: &mut Transaction<'static, MySql>) -> ArcResult<()> {
    let cfg = crate::config::config();
    let init_path = std::path::Path::new(&cfg.database_init_path);
    let data = load_json(&init_path.join("arc_data.json"))?;

    character_init(tx, &data).await?;
    item_init(tx, &data, init_path).await?;
    chart_init(tx, &data).await?;
    course_init(tx, init_path).await?;
    role_power_init(tx, &data).await?;
    Ok(())
}

async fn character_init(tx: &mut Transaction<'static, MySql>, data: &Value) -> ArcResult<()> {
    let char_list = data
        .get("char")
        .and_then(|v| v.as_array())
        .ok_or_else(|| ArcError::new("arc_data: char missing"))?;
    let char_core: Vec<String> = data
        .get("char_core")
        .and_then(|v| v.as_object())
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default();

    for (i, name) in char_list.iter().enumerate() {
        let name = name.as_str().unwrap_or("");
        if name.is_empty() {
            continue;
        }
        let skill_requires_uncap: i64 = if i == 2 { 1 } else { 0 };
        let (max_level, uncapable): (i64, i64) = if char_core.iter().any(|c| c == &i.to_string()) {
            (30, 1)
        } else {
            (20, 0)
        };
        sqlx::query("insert into characters values(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)")
            .bind(i as i64)
            .bind(name)
            .bind(max_level)
            .bind(arr_f64(data.get("frag1").unwrap_or(&Value::Null), i))
            .bind(arr_f64(data.get("prog1").unwrap_or(&Value::Null), i))
            .bind(arr_f64(data.get("overdrive1").unwrap_or(&Value::Null), i))
            .bind(arr_f64(data.get("frag20").unwrap_or(&Value::Null), i))
            .bind(arr_f64(data.get("prog20").unwrap_or(&Value::Null), i))
            .bind(arr_f64(data.get("overdrive20").unwrap_or(&Value::Null), i))
            .bind(arr_f64(data.get("frag30").unwrap_or(&Value::Null), i))
            .bind(arr_f64(data.get("prog30").unwrap_or(&Value::Null), i))
            .bind(arr_f64(data.get("overdrive30").unwrap_or(&Value::Null), i))
            .bind(arr_str(data.get("skill_id").unwrap_or(&Value::Null), i))
            .bind(arr_i64(
                data.get("skill_unlock_level").unwrap_or(&Value::Null),
                i,
            ))
            .bind(skill_requires_uncap)
            .bind(arr_str(
                data.get("skill_id_uncap").unwrap_or(&Value::Null),
                i,
            ))
            .bind(arr_i64(data.get("char_type").unwrap_or(&Value::Null), i))
            .bind(uncapable)
            .execute(&mut **tx)
            .await?;
    }

    if let Some(char_core) = data.get("char_core").and_then(|v| v.as_object()) {
        for (i, cores) in char_core {
            let idx: i64 = i.parse().unwrap_or(0);
            let empty = Vec::new();
            let cores = cores.as_array().unwrap_or(&empty);
            for c in cores.iter() {
                let core_id = c.get("core_id").and_then(|v| v.as_str()).unwrap_or("");
                let amount = c.get("amount").and_then(|v| v.as_i64()).unwrap_or(0);
                sqlx::query("insert into char_item values(?,?,'core',?)")
                    .bind(idx)
                    .bind(core_id)
                    .bind(amount)
                    .execute(&mut **tx)
                    .await?;
            }
        }
    }
    Ok(())
}

async fn insert_items(
    tx: &mut Transaction<'static, MySql>,
    items: Vec<(String, &str)>,
) -> ArcResult<()> {
    for (item_id, item_type) in items {
        sqlx::query("insert into item values(?,?,1)")
            .bind(item_id)
            .bind(item_type)
            .execute(&mut **tx)
            .await?;
    }
    Ok(())
}

async fn item_init(
    tx: &mut Transaction<'static, MySql>,
    data: &Value,
    init_path: &std::path::Path,
) -> ArcResult<()> {
    let strs = |key: &str| -> Vec<String> {
        data.get(key)
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .map(|x| x.as_str().unwrap_or("").to_string())
                    .collect()
            })
            .unwrap_or_default()
    };

    insert_items(
        tx,
        strs("cores").iter().map(|s| (s.clone(), "core")).collect(),
    )
    .await?;
    let mut world_songs = strs("world_songs");
    world_songs.extend(strs("song_items"));
    insert_items(
        tx,
        world_songs
            .iter()
            .map(|s| (s.clone(), "world_song"))
            .collect(),
    )
    .await?;
    insert_items(
        tx,
        strs("world_unlocks")
            .iter()
            .map(|s| (s.clone(), "world_unlock"))
            .collect(),
    )
    .await?;
    insert_items(
        tx,
        strs("course_banners")
            .iter()
            .map(|s| (s.clone(), "course_banner"))
            .collect(),
    )
    .await?;
    insert_items(
        tx,
        strs("online_banners")
            .iter()
            .map(|s| (s.clone(), "online_banner"))
            .collect(),
    )
    .await?;

    insert_items(
        tx,
        vec![
            ("fragment".into(), "fragment"),
            ("memory".into(), "memory"),
            ("anni5tix".into(), "anni5tix"),
            ("pick_ticket".into(), "pick_ticket"),
        ],
    )
    .await?;

    // packs + singles
    for file in ["packs.json", "singles.json"] {
        let purchases = load_json(&init_path.join(file))?;
        if let Some(arr) = purchases.as_array() {
            for p in arr {
                crate::core::purchase::insert_purchase_from_dict(tx, p).await?;
            }
        }
    }

    insert_items(tx, vec![("innocence".into(), "world_song")]).await?;
    Ok(())
}

async fn chart_init(tx: &mut Transaction<'static, MySql>, data: &Value) -> ArcResult<()> {
    if let Some(charts) = data.get("new_charts").and_then(|v| v.as_array()) {
        for x in charts {
            let song_id = x.get("song_id").and_then(|v| v.as_str()).unwrap_or("");
            let name = x.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let charts_arr = x
                .get("charts")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            let mut stmt = sqlx::query("insert ignore into chart values(?,?,?,?,?,?,?)")
                .bind(song_id)
                .bind(name);
            for i in 0..5 {
                let v = charts_arr.get(i).and_then(|v| v.as_i64()).unwrap_or(-1);
                stmt = stmt.bind(v);
            }
            stmt.execute(&mut **tx).await?;
        }
    }
    Ok(())
}

async fn course_init(
    tx: &mut Transaction<'static, MySql>,
    init_path: &std::path::Path,
) -> ArcResult<()> {
    let courses = load_json(&init_path.join("courses.json"))?;
    if let Some(arr) = courses.as_array() {
        for c in arr {
            crate::core::course::insert_course_from_dict(tx, c).await?;
        }
    }
    Ok(())
}

async fn role_power_init(tx: &mut Transaction<'static, MySql>, data: &Value) -> ArcResult<()> {
    let role = data
        .get("role")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let role_caption = data
        .get("role_caption")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    for (i, r) in role.iter().enumerate() {
        sqlx::query("insert into role values(?,?)")
            .bind(r.as_str().unwrap_or(""))
            .bind(role_caption.get(i).and_then(|v| v.as_str()).unwrap_or(""))
            .execute(&mut **tx)
            .await?;
    }
    let power = data
        .get("power")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let power_caption = data
        .get("power_caption")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    for (i, p) in power.iter().enumerate() {
        sqlx::query("insert into power values(?,?)")
            .bind(p.as_str().unwrap_or(""))
            .bind(power_caption.get(i).and_then(|v| v.as_str()).unwrap_or(""))
            .execute(&mut **tx)
            .await?;
    }
    if let Some(role_power) = data.get("role_power").and_then(|v| v.as_object()) {
        for (r, powers) in role_power {
            if let Some(list) = powers.as_array() {
                for p in list {
                    sqlx::query("insert into role_power values(?,?)")
                        .bind(r)
                        .bind(p.as_str().unwrap_or(""))
                        .execute(&mut **tx)
                        .await?;
                }
            }
        }
    }
    Ok(())
}
