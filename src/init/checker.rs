//! FileChecker / startup checks, ported from core/init.py (FileChecker).

use sqlx::MySql;

use crate::error::ArcResult;

pub struct FileChecker;

impl FileChecker {
    pub async fn check_before_run(&self) -> Result<(), String> {
        if !self.check_song_file().await {
            return Err("song file check failed".into());
        }
        if !self.check_content_bundle().await {
            return Err("content bundle check failed".into());
        }
        if let Err(e) = self.check_database().await {
            log::error!("Failed to check or initialize database: {e}");
            return Err("database check failed".into());
        }
        if !self.check_world_map().await {
            return Err("world map check failed".into());
        }
        Ok(())
    }

    fn check_folder(&self, path: &str) -> bool {
        let ok = std::path::Path::new(path).is_dir();
        if !ok {
            log::warn!("Folder `{}` is missing.", path);
        }
        ok
    }

    /// Initialize song data caches (SonglistParser + md5 pre-calculation).
    pub async fn check_song_file(&self) -> bool {
        let cfg = crate::config::config();
        let f = self.check_folder(&cfg.song_file_folder_path);
        log::info!("Initialize song data...");
        let t0 = std::time::Instant::now();
        match crate::core::download::initialize_song_cache().await {
            Ok(()) => {
                log::info!(
                    "Song data initialized in {:.1}s.",
                    t0.elapsed().as_secs_f32()
                );
                if !cfg.song_file_hash_pre_calculate {
                    log::info!("Song file hash pre-calculate is disabled.");
                }
            }
            Err(e) => {
                log::error!("Song data initialization error: {e}");
                return false;
            }
        }
        f
    }

    pub async fn check_content_bundle(&self) -> bool {
        let cfg = crate::config::config();
        let f = self.check_folder(&cfg.content_bundle_folder_path);
        log::info!("Initialize content bundle data...");
        if let Err(e) = crate::core::bundle::BundleParser::parse().await {
            log::error!("Content bundle data initialization error: {e}");
            return false;
        }
        f
    }

    /// Database check + init/upgrade chain.
    pub async fn check_database(&self) -> ArcResult<()> {
        let _cfg = crate::config::config();
        crate::db::ensure_database(None).await?;

        // create tables
        {
            let mut tx = crate::state::db_pool().begin().await?;
            crate::init::schema::create_tables(&mut tx).await?;
            tx.commit().await?;
        }

        let pool = crate::state::db_pool();
        crate::init::schema::ensure_indexes(&pool).await?;
        let (version, log_version) = {
            let mut tx = pool.begin().await?;
            let v = crate::init::schema::get_main_version(&mut tx).await?;
            let lv = crate::init::schema::get_log_version(&mut tx).await?;
            tx.commit().await?;
            (v, lv)
        };

        let mut version = version;
        if version.is_none() {
            // Check whether there is existing user data.
            let mut tx = pool.begin().await?;
            let tables = crate::db::kv::existing_tables(&mut tx).await;
            let has_data = if tables.iter().any(|t| t == "user") {
                let r: (i64,) = sqlx::query_as("select exists(select 1 from user)")
                    .fetch_one(&mut *tx)
                    .await?;
                r.0 == 1
            } else {
                false
            };
            tx.commit().await?;

            if has_data {
                log::warn!("Database has data but no version row, marking as current version.");
                let mut tx = pool.begin().await?;
                crate::init::schema::set_main_version(&mut tx).await?;
                tx.commit().await?;
            } else {
                log::info!("Empty database detected, initializing base data ...");
                let mut tx = pool.begin().await?;
                crate::init::database_init::init_database_data(&mut tx).await?;
                crate::init::schema::set_main_version(&mut tx).await?;
                crate::init::schema::set_log_version(&mut tx).await?;
                tx.commit().await?;
            }

            let mut tx = pool.begin().await?;
            version = crate::init::schema::get_main_version(&mut tx).await?;
            tx.commit().await?;
        }

        if version.as_deref() != Some(crate::constant::ARCAEA_DATABASE_VERSION) {
            log::warn!(
                "Database version is {}, expected {}.",
                version.as_deref().unwrap_or(""),
                crate::constant::ARCAEA_DATABASE_VERSION
            );
            let mut tx = pool.begin().await?;
            crate::init::upgrade::DatabaseUpgrade
                .upgrade(&mut tx, version.as_deref().unwrap_or("0.0.0"))
                .await?;
            tx.commit().await?;
        }

        if log_version.as_deref() != Some(crate::constant::ARCAEA_LOG_DATABASE_VERSION) {
            let mut tx = pool.begin().await?;
            crate::init::schema::set_log_version(&mut tx).await?;
            tx.commit().await?;
        }
        Ok(())
    }

    /// World map data + unindexed score migration.
    pub async fn check_world_map(&self) -> bool {
        let cfg = crate::config::config();
        let f = self.check_folder(&cfg.world_map_folder_path);
        log::info!("Initialize world map data...");
        if let Err(e) = crate::core::world::MapParser::parse().await {
            log::error!("World map initialization error: {e}");
            return false;
        }
        if let Err(e) = crate::core::operation::migrate_unindexed_song_scores().await {
            log::error!("Unindexed score migration error: {e}");
            return false;
        }
        f
    }
}

/// Silence unused-import for MySql when handlers move around.
pub type _Tx = MySql;
