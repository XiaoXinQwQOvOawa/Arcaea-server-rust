//! Database version upgrade, ported from core/init.py (DatabaseUpgrade).

use sqlx::{MySql, Transaction};

use crate::error::ArcResult;
use crate::init::schema;
use crate::util::{parse_version, version_cmp};

pub struct DatabaseUpgrade;

impl DatabaseUpgrade {
    pub async fn upgrade(
        &self,
        tx: &mut Transaction<'static, MySql>,
        old_version: &str,
    ) -> ArcResult<()> {
        log::info!(
            "Upgrading database from {} to {} ...",
            old_version,
            crate::constant::ARCAEA_DATABASE_VERSION
        );
        let old = parse_version(old_version);

        if version_cmp(&old, &parse_version("2.11.3.13")) == std::cmp::Ordering::Less {
            sqlx::query("update user set world_rank_score = 0")
                .execute(&mut **tx)
                .await?;
        }
        if version_cmp(&old, &parse_version("2.12.1.15")) == std::cmp::Ordering::Less {
            sqlx::query("update user set rating_ptt = 0")
                .execute(&mut **tx)
                .await?;
        }
        if version_cmp(&old, &parse_version("2.12.1.20")) == std::cmp::Ordering::Less {
            crate::db::kv::remove_user_data(tx, crate::db::kv::DEFAULT_ADMIN_USER_ID).await?;
            crate::db::kv::remove_user_data_log(tx, crate::db::kv::DEFAULT_ADMIN_USER_ID).await?;
        }
        if version_cmp(&old, &parse_version("2.12.1.24")) == std::cmp::Ordering::Less {
            // v2.12.1.24: Arknights Collaboration pack price corrected to 1000.
            sqlx::query(
                "update purchase set price = 1000, orig_price = 1000 where purchase_name = 'arknights'",
            )
            .execute(&mut **tx)
            .await?;
        }

        self.sync_content(tx).await?;
        self.rebuild_user_char_full(tx).await?;

        schema::set_main_version(tx).await?;
        schema::set_log_version(tx).await?;
        log::info!("Database upgrade finished.");
        Ok(())
    }

    /// Insert new characters / items / purchases / charts idempotently
    /// (_sync_content).
    async fn sync_content(&self, tx: &mut Transaction<'static, MySql>) -> ArcResult<()> {
        let cfg = crate::config::config();
        let init_path = std::path::Path::new(&cfg.database_init_path);
        let text = std::fs::read_to_string(init_path.join("arc_data.json"))
            .map_err(|e| crate::error::ArcError::new(format!("read arc_data.json: {e}")))?;
        let data: serde_json::Value = serde_json::from_str(&text)
            .map_err(|e| crate::error::ArcError::new(format!("parse arc_data.json: {e}")))?;

        let str_arr = |key: &str| -> Vec<String> {
            data.get(key)
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .map(|x| x.as_str().unwrap_or("").to_string())
                        .collect()
                })
                .unwrap_or_default()
        };
        let f64_at = |key: &str, i: usize| -> f64 {
            data.get(key)
                .and_then(|v| v.get(i))
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0)
        };
        let i64_at = |key: &str, i: usize| -> i64 {
            data.get(key)
                .and_then(|v| v.get(i))
                .and_then(|v| v.as_i64())
                .unwrap_or(0)
        };
        let str_at = |key: &str, i: usize| -> String {
            data.get(key)
                .and_then(|v| v.get(i))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string()
        };

        let char_list = str_arr("char");
        let char_core: Vec<String> = data
            .get("char_core")
            .and_then(|v| v.as_object())
            .map(|m| m.keys().cloned().collect())
            .unwrap_or_default();

        for (i, name) in char_list.iter().enumerate() {
            if name.is_empty() {
                continue;
            }
            let uncapable: i64 = if char_core.iter().any(|c| c == &i.to_string()) {
                1
            } else {
                0
            };
            sqlx::query(
                "insert ignore into characters values(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
            )
            .bind(i as i64)
            .bind(name)
            .bind(if uncapable == 1 { 30 } else { 20 })
            .bind(f64_at("frag1", i))
            .bind(f64_at("prog1", i))
            .bind(f64_at("overdrive1", i))
            .bind(f64_at("frag20", i))
            .bind(f64_at("prog20", i))
            .bind(f64_at("overdrive20", i))
            .bind(f64_at("frag30", i))
            .bind(f64_at("prog30", i))
            .bind(f64_at("overdrive30", i))
            .bind(str_at("skill_id", i))
            .bind(i64_at("skill_unlock_level", i))
            .bind(if i == 2 { 1 } else { 0 })
            .bind(str_at("skill_id_uncap", i))
            .bind(i64_at("char_type", i))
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
                    sqlx::query("insert ignore into char_item values(?,?,'core',?)")
                        .bind(idx)
                        .bind(core_id)
                        .bind(amount)
                        .execute(&mut **tx)
                        .await?;
                }
            }
        }

        let mut items: Vec<(String, &str)> = str_arr("cores")
            .iter()
            .map(|s| (s.clone(), "core"))
            .collect();
        let mut world_songs = str_arr("world_songs");
        world_songs.extend(str_arr("song_items"));
        items.extend(world_songs.iter().map(|s| (s.clone(), "world_song")));
        items.extend(
            str_arr("world_unlocks")
                .iter()
                .map(|s| (s.clone(), "world_unlock")),
        );
        items.extend(
            str_arr("course_banners")
                .iter()
                .map(|s| (s.clone(), "course_banner")),
        );
        items.extend(
            str_arr("online_banners")
                .iter()
                .map(|s| (s.clone(), "online_banner")),
        );
        items.push(("fragment".into(), "fragment"));
        items.push(("memory".into(), "memory"));
        items.push(("anni5tix".into(), "anni5tix"));
        items.push(("pick_ticket".into(), "pick_ticket"));
        items.push(("innocence".into(), "world_song"));
        for (item_id, item_type) in items {
            sqlx::query("insert ignore into item values(?,?,1)")
                .bind(item_id)
                .bind(item_type)
                .execute(&mut **tx)
                .await?;
        }

        for file in ["packs.json", "singles.json"] {
            let purchases: serde_json::Value = serde_json::from_str(
                &std::fs::read_to_string(init_path.join(file))
                    .map_err(|e| crate::error::ArcError::new(format!("read {file}: {e}")))?,
            )
            .map_err(|e| crate::error::ArcError::new(format!("parse {file}: {e}")))?;
            if let Some(arr) = purchases.as_array() {
                for p in arr {
                    let purchase_name = p
                        .get("name")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let exists: (i64,) = sqlx::query_as(
                        "select exists(select 1 from purchase where purchase_name = ?)",
                    )
                    .bind(&purchase_name)
                    .fetch_one(&mut **tx)
                    .await?;
                    if exists.0 == 0 {
                        database_init_insert_purchase(tx, p).await?;
                    } else {
                        crate::core::purchase::insert_purchase_items(tx, &purchase_name, p).await?;
                    }
                }
            }
        }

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

    async fn rebuild_user_char_full(&self, tx: &mut Transaction<'static, MySql>) -> ArcResult<()> {
        sqlx::query("delete from user_char_full")
            .execute(&mut **tx)
            .await?;
        sqlx::query(
            "insert into user_char_full
                (user_id, character_id, level, exp, is_uncapped, is_uncapped_override, skill_flag)
            select u.user_id, ch.character_id, ch.max_level,
                   case when ch.max_level = 30 then 25000 else 10000 end,
                   ch.is_uncapped, 0, 0
            from user u cross join characters ch",
        )
        .execute(&mut **tx)
        .await?;
        Ok(())
    }
}

async fn database_init_insert_purchase(
    tx: &mut Transaction<'static, MySql>,
    p: &serde_json::Value,
) -> ArcResult<()> {
    // full insert including purchase row
    crate::core::purchase::insert_purchase_from_dict(tx, p).await
}
