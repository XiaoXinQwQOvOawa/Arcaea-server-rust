#![recursion_limit = "256"]
// Faithful port: some Python-equivalent helpers/api surface remain intentionally unused.
#![allow(dead_code)]
#![allow(clippy::type_complexity)]
#![allow(clippy::wrong_self_convention)]
#![allow(clippy::too_many_arguments)]
#![allow(clippy::needless_range_loop)]

mod admin_api;
mod bgtask;
mod config;
mod constant;
mod core;
mod db;
mod error;
mod game_api;
mod http;
mod init;
mod limiter;
mod linkplay;
mod logger;
mod state;
mod util;

use std::net::SocketAddr;

use crate::config::config;

fn print_and_exit(message: &str) -> ! {
    log::error!("{message}");
    eprintln!("{message}");
    std::process::exit(1);
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    let check_only = args.iter().any(|a| a == "--check");
    let config_path = args
        .windows(2)
        .find(|w| w[0] == "--config")
        .map(|w| w[1].clone())
        .or_else(|| std::env::var("ARCAEA_SERVER_CONFIG").ok())
        .unwrap_or_else(|| "config.toml".to_string());

    // Resolve the config path before chdir, then switch the working directory
    // to the executable's folder (main.py does os.chdir(sys.path[0])) so that
    // the relative data/log paths in the config resolve next to the binary.
    let resolved_config = std::fs::canonicalize(&config_path)
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|_| config_path.clone());
    if let Err(e) = config::load_config(&resolved_config) {
        eprintln!("{e}");
        std::process::exit(1);
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let _ = std::env::set_current_dir(dir);
        }
    }
    if let Err(e) = logger::init_logger(config()) {
        eprintln!("{e}");
        std::process::exit(1);
    }

    log::info!(
        "Arcaea Server Rust {} starting (config: {})",
        constant::ARCAEA_SERVER_VERSION,
        config_path
    );

    if check_only {
        let cfg = config();
        println!("config file: {config_path}");
        println!("host: {}:{}", cfg.host, cfg.port);
        println!(
            "mysql: {}@{}:{}/{}",
            cfg.mysql_user, cfg.mysql_host, cfg.mysql_port, cfg.mysql_database
        );
        println!("game api prefixes: {:?}", cfg.game_api_prefix);
        println!(
            "linkplay: {} udp={} tcp={}",
            cfg.linkplay_host, cfg.linkplay_udp_port, cfg.linkplay_tcp_port
        );
        println!("song folder: {}", cfg.song_file_folder_path);
        println!("bundle folder: {}", cfg.content_bundle_folder_path);
        println!("world map folder: {}", cfg.world_map_folder_path);
        return;
    }

    // 1. ensure database exists (no db selected yet)
    if let Err(e) = db::ensure_database(None).await {
        print_and_exit(&format!("Failed to initialize MySQL database: {e}"));
    }

    // 2. pool + global state
    let pool = match db::connect_pool().await {
        Ok(p) => p,
        Err(e) => print_and_exit(&format!("Failed to connect to MySQL: {e}")),
    };
    state::set_db_pool(pool);

    // 3. file/database checks (core/init.py FileChecker)
    if let Err(e) = init::checker::FileChecker.check_before_run().await {
        print_and_exit(&format!(
            "Some errors occurred, the server will not run: {e}"
        ));
    }

    // 4. cache refresh markers polling (PHP admin writes DB markers)
    core::cache_reload::initialize_cache_refresh_state().await;
    tokio::spawn(async {
        loop {
            let interval = config().cache_refresh_poll_interval.max(0.1);
            tokio::time::sleep(std::time::Duration::from_secs_f64(interval)).await;
            core::cache_reload::poll_cache_refresh_requests().await;
        }
    });

    // 5. link play server (in-process tasks, replacing the Python subprocess)
    if !config().linkplay_host.is_empty() && config().set_linkplay_server_as_sub_process {
        if let Err(e) = linkplay::spawn_server().await {
            log::error!("Failed to start link play server: {e}");
        }
    }

    if !config().ssl_cert.is_empty() || !config().ssl_key.is_empty() {
        log::warn!(
            "SSL_CERT/SSL_KEY are configured, but the Rust server listens on plain HTTP; \
             terminate TLS in a reverse proxy (nginx) or extend main.rs with rustls."
        );
    }

    // 6. HTTP server
    let app = http::build_router();
    let addr = format!("{}:{}", config().host, config().port);
    let listener = match tokio::net::TcpListener::bind(&addr).await {
        Ok(l) => l,
        Err(e) => print_and_exit(&format!("Failed to bind {addr}: {e}")),
    };
    log::info!("Running HTTP server on {addr} ...");
    if let Err(e) = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await
    {
        print_and_exit(&format!("HTTP server error: {e}"));
    }
}
