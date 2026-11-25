//! Logging setup, replacing main.py's dictConfig:
//! file log (1MB rotation, 1 backup) in LOG_FOLDER_PATH + console mirror.

use flexi_logger::{Cleanup, Criterion, Duplicate, FileSpec, Logger, Naming, WriteMode};
use log::LevelFilter;

pub fn init_logger(cfg: &crate::config::Config) -> Result<(), String> {
    std::fs::create_dir_all(&cfg.log_folder_path)
        .map_err(|e| format!("cannot create log folder: {e}"))?;

    // root level: everything is written to the file; console mirrors a subset
    let console = if cfg.allow_info_log {
        Duplicate::Info
    } else if cfg.allow_warning_log {
        Duplicate::Warn
    } else {
        Duplicate::Error
    };

    // For debug/trace, keep sqlx at info so its per-statement logs do not
    // drown the application's own packet-level logs.
    let level = cfg.log_level.trim().to_ascii_lowercase();
    let filter = match level.as_str() {
        "debug" => "info,arcaea_server=debug".to_string(),
        "trace" => "info,arcaea_server=trace".to_string(),
        "" => "info".to_string(),
        _ => level,
    };
    Logger::try_with_str(&filter)
        .or_else(|_| Logger::try_with_str("info"))
        .map_err(|e| e.to_string())?
        .format(|w, _now, record| {
            writeln!(
                w,
                "[{}] {} in {}: {}",
                chrono::Local::now().format("%Y-%m-%d %H:%M:%S"),
                record.level(),
                record.module_path().unwrap_or(""),
                record.args()
            )
        })
        .log_to_file(
            FileSpec::default()
                .directory(&cfg.log_folder_path)
                .basename("server"),
        )
        .rotate(
            Criterion::Size(1024 * 1024),
            Naming::NumbersDirect,
            Cleanup::KeepLogAndCompressedFiles(1, 1),
        )
        .duplicate_to_stderr(console)
        .write_mode(WriteMode::Direct)
        .start()
        .map_err(|e| format!("logger start failed: {e}"))?;
    Ok(())
}

#[allow(dead_code)]
fn _level_filter(_: LevelFilter) {}
