//! Database-marker cache refresh polling, ported from core/cache_reload.py.
//! The PHP admin panel writes markers into the `config` table; this module
//! polls them and re-initializes song/bundle/map caches.

use std::collections::HashMap;
use std::sync::Mutex;

use once_cell::sync::Lazy;

use crate::config::config;
use crate::error::ArcResult;

pub const TASK_CONFIG_IDS: &[(&str, &str)] = &[
    ("songhash", "admin_cache_refresh_songhash"),
    ("bundle", "admin_cache_refresh_bundle"),
    ("worldmap", "admin_cache_refresh_worldmap"),
];

static STATE: Lazy<Mutex<(HashMap<String, Option<String>>, f64)>> =
    Lazy::new(|| Mutex::new((HashMap::new(), 0.0)));

async fn load_task_markers() -> ArcResult<HashMap<String, String>> {
    let ids: Vec<&str> = TASK_CONFIG_IDS.iter().map(|(_, c)| *c).collect();
    let placeholders = vec!["?"; ids.len()].join(",");
    let sql = format!("select id, value from config where id in ({placeholders})");
    crate::db::with_conn(move |tx| {
        Box::pin(async move {
            let mut q = sqlx::query_as::<_, (String, Option<String>)>(&sql);
            for id in &ids {
                q = q.bind(*id);
            }
            let mut result = HashMap::new();
            for (id, value) in q.fetch_all(&mut **tx).await? {
                result.insert(id, value.unwrap_or_default());
            }
            Ok(result)
        })
    })
    .await
}

/// initialize_cache_refresh_state: record current markers at startup.
pub async fn initialize_cache_refresh_state() {
    let markers = match load_task_markers().await {
        Ok(m) => m,
        Err(e) => {
            log::warn!("Failed to initialize cache refresh state: {e}");
            return;
        }
    };
    let mut state = STATE.lock().unwrap();
    state.0.clear();
    for (task, config_id) in TASK_CONFIG_IDS {
        state.0.insert(
            task.to_string(),
            Some(markers.get(*config_id).cloned().unwrap_or_default()),
        );
    }
    state.1 = monotonic_secs();
}

fn monotonic_secs() -> f64 {
    static START: once_cell::sync::Lazy<std::time::Instant> =
        once_cell::sync::Lazy::new(std::time::Instant::now);
    START.elapsed().as_secs_f64()
}

/// poll_cache_refresh_requests: run tasks whose markers changed.
pub async fn poll_cache_refresh_requests() {
    let interval = config().cache_refresh_poll_interval.max(0.0);
    {
        let state = STATE.lock().unwrap();
        if monotonic_secs() - state.1 < interval {
            return;
        }
    }

    let markers = match load_task_markers().await {
        Ok(m) => m,
        Err(e) => {
            log::warn!("Failed to load cache refresh markers: {e}");
            return;
        }
    };

    let mut tasks_to_run: Vec<(String, String)> = Vec::new();
    {
        let mut state = STATE.lock().unwrap();
        state.1 = monotonic_secs();
        for (task, config_id) in TASK_CONFIG_IDS {
            let current = markers.get(*config_id).cloned().unwrap_or_default();
            match state.0.get(*task) {
                None => {
                    state.0.insert(task.to_string(), Some(current));
                }
                Some(previous) => {
                    let previous = previous.clone().unwrap_or_default();
                    if previous != current {
                        if current.is_empty() {
                            // Clearing a marker is not a refresh request; the
                            // Python original only runs non-empty markers.
                            state.0.insert(task.to_string(), Some(current));
                        } else {
                            // Do not record the marker yet: a failed task must
                            // stay pending and be retried on the next poll.
                            tasks_to_run.push((task.to_string(), current));
                        }
                    }
                }
            }
        }
    }

    for (task, marker) in tasks_to_run {
        let result = match task.as_str() {
            "songhash" => {
                crate::core::operation::run_operation(
                    "refresh_song_file_cache",
                    &serde_json::json!({}),
                )
                .await
            }
            "bundle" => {
                crate::core::bundle::BundleParser::re_init();
                Ok(())
            }
            "worldmap" => crate::core::world::MapParser::parse().await,
            _ => Ok(()),
        };
        match result {
            Ok(()) => {
                log::info!("Cache refresh task `{task}` finished.");
                STATE
                    .lock()
                    .unwrap()
                    .0
                    .insert(task, Some(marker));
            }
            Err(e) => log::error!("Cache refresh task `{task}` failed: {e}"),
        }
    }
}
