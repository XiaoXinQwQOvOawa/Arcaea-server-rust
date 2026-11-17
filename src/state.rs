//! Shared runtime state: DB pool, songlist parser, bundle parser, map parser
//! caches. Python keeps these as class attributes / module globals; here they
//! live in a global `AppState` guarded by RwLock.

use std::sync::Arc;

use once_cell::sync::Lazy;
use parking_lot::RwLock;
use sqlx::MySqlPool;

pub struct AppStateInner {
    pub db_pool: Option<MySqlPool>,
    /// admin cache refresh markers last seen (task id -> value)
    pub cache_markers: std::collections::HashMap<String, String>,
}

pub static STATE: Lazy<RwLock<AppStateInner>> = Lazy::new(|| {
    RwLock::new(AppStateInner {
        db_pool: None,
        cache_markers: std::collections::HashMap::new(),
    })
});

pub fn set_db_pool(pool: MySqlPool) {
    STATE.write().db_pool = Some(pool);
}

pub fn db_pool() -> MySqlPool {
    STATE
        .read()
        .db_pool
        .clone()
        .expect("database pool not initialized")
}

/// A clone-able handle passed to axum handlers.
#[derive(Clone)]
pub struct App {
    pub pool: MySqlPool,
}

impl App {
    pub fn new(pool: MySqlPool) -> Self {
        Self { pool }
    }
}

pub type SharedApp = Arc<App>;
