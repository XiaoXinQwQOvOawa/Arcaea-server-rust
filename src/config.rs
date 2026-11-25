//! Configuration, ported from core/config_manager.py.
//!
//! All field names and default values match the Python `Config` class.
//! The user config is `config.toml`; only listed keys override defaults
//! (the equivalent of ConfigManager.load).

use std::collections::HashMap;
use std::path::Path;
use std::sync::OnceLock;

use serde::Deserialize;

pub static CONFIG: OnceLock<Config> = OnceLock::new();

/// Access the global config. Panics if called before init.
pub fn config() -> &'static Config {
    CONFIG.get().expect("config not initialized")
}

/// Load the global config from a TOML file. Called once from main.
pub fn load_config(path: &str) -> Result<(), String> {
    let cfg = Config::from_file(path)?;
    CONFIG
        .set(cfg)
        .map_err(|_| "config already initialized".to_string())
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NginxRemoteOptions {
    pub download_link_host: String,
    pub download_link_prefix: String,
    pub bundle_download_link_host: String,
    pub bundle_download_link_prefix: String,
    pub secret_key: String,
}

impl Default for NginxRemoteOptions {
    fn default() -> Self {
        Self {
            download_link_host: "http://please.change.this.to.your.domain:port".into(),
            download_link_prefix: "/arcaea_server_download".into(),
            bundle_download_link_host: "http://please.change.this.to.your.domain:port".into(),
            bundle_download_link_prefix: "/arcaea_server_bundle_download".into(),
            secret_key: "nginx_secure_link_md5_secret_key".into(),
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RemoteDownloadOptions {
    pub nginx: Option<NginxRemoteOptions>,
    // s3 mode intentionally not ported
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    // ---- 一、主服务器网络配置 ----
    pub host: String,
    pub port: u16,
    /// deploy mode is obsolete in the Rust port (single tokio server); kept for config compat
    pub deploy_mode: String,
    pub use_proxy_fix: bool,
    pub use_cors: bool,

    // ---- 二、启动与资源初始化配置 ----
    pub song_file_hash_pre_calculate: bool,
    pub cache_refresh_poll_interval: f64,
    pub set_linkplay_server_as_sub_process: bool,
    /// 日志级别（info / debug / trace）；debug 会输出 Link Play 报文级日志
    pub log_level: String,

    // ---- 三、游戏 API 路由配置 ----
    pub game_api_prefix: Vec<String>,
    pub old_game_api_prefix: Vec<String>,
    pub allow_appversion: Vec<String>,

    // ---- 四、Link Play ----
    pub linkplay_host: String,
    pub linkplay_udp_port: u16,
    pub linkplay_tcp_port: u16,
    pub linkplay_authentication: String,
    pub linkplay_display_host: String,
    pub linkplay_tcp_secret_key: String,

    // ---- 五、HTTPS / SSL ----
    pub ssl_cert: String,
    pub ssl_key: String,

    // ---- 六、游戏功能与世界排名 ----
    pub is_aprilfools: bool,
    pub enable_world_rank: bool,
    pub world_rank_max: i64,
    pub available_map: Vec<String>,

    // ---- 七、网页管理后台与 API 安全 ----
    pub username: String,
    pub password: String,
    pub secret_key: String,
    pub api_token: String,
    pub web_admin_token: String,

    // ---- 八、歌曲与内容包下载地址 ----
    pub download_link_prefix: String,
    pub bundle_download_link_prefix: String,
    pub download_use_nginx_x_accel_redirect: bool,
    pub nginx_x_accel_redirect_prefix: String,
    pub bundle_nginx_x_accel_redirect_prefix: String,
    pub remote_download_mode: String,
    pub remote_download_options: RemoteDownloadOptions,

    // ---- 九、下载频率与有效期 ----
    pub download_times_limit: i64,
    pub download_time_gap_limit: i64,
    pub download_forbid_when_no_item: bool,
    pub download_force_remote: bool,
    pub bundle_download_times_limit: String,
    pub bundle_download_time_gap_limit: i64,

    // ---- 十、账号登录与多设备 ----
    pub login_device_number_limit: i64,
    pub allow_login_same_device: bool,
    pub allow_ban_multidevice_user_auto: bool,
    pub enable_login_guard: bool,
    pub login_guard_ban_days: i64,

    // ---- 十一、成绩校验 ----
    pub allow_score_with_no_song: bool,
    pub allow_all_score: bool,

    // ---- 十二、日志 ----
    pub allow_info_log: bool,
    pub allow_warning_log: bool,

    // ---- 十三、新用户 ----
    pub default_memories: i64,
    pub update_with_new_character_data: bool,

    // ---- 十四、全解 ----
    pub full_unlock_default: bool,
    pub world_song_full_unlock_without_map: bool,
    pub save_full_unlock: bool,
    pub allow_self_account_delete: bool,

    // ---- 十六、PTT 权重 ----
    pub best30_weight: f64,
    pub recent10_weight: f64,
    pub best10_weight: f64,
    pub best50_weight: f64,
    pub clear_bonus: f64,

    // ---- 十七、invasion 权重 ----
    pub invasion_start_weight: f64,
    pub invasion_hard_weight: f64,

    // ---- 十八、好友 ----
    pub max_friend_count: i64,

    // ---- 十九、路径 ----
    pub world_map_folder_path: String,
    pub song_file_folder_path: String,
    pub songlist_file_path: String,
    pub song_md5_cache_path: String,
    pub content_bundle_folder_path: String,

    // ---- MySQL ----
    pub mysql_host: String,
    pub mysql_port: u16,
    pub mysql_user: String,
    pub mysql_password: String,
    pub mysql_database: String,
    pub mysql_charset: String,
    pub mysql_unix_socket: Option<String>,
    pub mysql_connect_timeout: u64,
    pub mysql_auto_create_database: bool,
    pub database_init_path: String,

    pub log_folder_path: String,

    // ---- 二十、限流 ----
    pub game_login_rate_limit: String,
    pub api_login_rate_limit: String,
    pub game_register_ip_rate_limit: String,
    pub game_register_device_rate_limit: String,

    // ---- 二十一、通知 ----
    pub notification_expire_time: i64,

    // Resend 邮件绑定配置（api/bind.py 中为硬编码常量，提到配置里）
    pub resend_api_key: String,
    pub resend_from: String,
    pub resend_api_url: String,
    pub bind_base_url: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            host: "0.0.0.0".into(),
            port: 80,
            deploy_mode: "flask_multithread".into(),
            use_proxy_fix: true,
            use_cors: false,

            song_file_hash_pre_calculate: true,
            cache_refresh_poll_interval: 1.0,
            set_linkplay_server_as_sub_process: true,
            log_level: "info".into(),

            game_api_prefix: vec!["/brieflywingtip/41".into(), "/".into()],
            old_game_api_prefix: vec![],
            allow_appversion: vec![],

            linkplay_host: "0.0.0.0".into(),
            linkplay_udp_port: 10900,
            linkplay_tcp_port: 10901,
            linkplay_authentication: "my_link_play_server".into(),
            linkplay_display_host: String::new(),
            linkplay_tcp_secret_key: "1145141919810".into(),

            ssl_cert: String::new(),
            ssl_key: String::new(),

            is_aprilfools: true,
            enable_world_rank: false,
            world_rank_max: 200,
            available_map: vec![],

            username: "admin".into(),
            password: "admin".into(),
            secret_key: "1145141919810".into(),
            api_token: String::new(),
            web_admin_token: String::new(),

            download_link_prefix: String::new(),
            bundle_download_link_prefix: String::new(),
            download_use_nginx_x_accel_redirect: false,
            nginx_x_accel_redirect_prefix: "/nginx_download/".into(),
            bundle_nginx_x_accel_redirect_prefix: "/nginx_bundle_download/".into(),
            remote_download_mode: "localhost".into(),
            remote_download_options: RemoteDownloadOptions::default(),

            download_times_limit: 3000,
            download_time_gap_limit: 1000,
            download_forbid_when_no_item: false,
            download_force_remote: false,
            bundle_download_times_limit: "1000/60 minutes".into(),
            bundle_download_time_gap_limit: 3000,

            login_device_number_limit: 1,
            allow_login_same_device: false,
            allow_ban_multidevice_user_auto: true,
            enable_login_guard: true,
            login_guard_ban_days: 30,

            allow_score_with_no_song: true,
            allow_all_score: false,

            allow_info_log: false,
            allow_warning_log: false,

            default_memories: 100000,
            update_with_new_character_data: true,

            full_unlock_default: false,
            world_song_full_unlock_without_map: false,
            save_full_unlock: false,
            allow_self_account_delete: false,

            best30_weight: 0.0,
            recent10_weight: 0.0,
            best10_weight: 1.0 / 60.0,
            best50_weight: 1.0 / 60.0,
            clear_bonus: 0.2,

            invasion_start_weight: 0.1,
            invasion_hard_weight: 0.1,

            max_friend_count: 50,

            world_map_folder_path: "./database/map/".into(),
            song_file_folder_path: "./database/songs/".into(),
            songlist_file_path: "./database/songs/songlist".into(),
            song_md5_cache_path: "./database/song_md5_cache.json".into(),
            content_bundle_folder_path: "./database/bundle/".into(),

            mysql_host: "127.0.0.1".into(),
            mysql_port: 3306,
            mysql_user: "arcaea".into(),
            mysql_password: String::new(),
            mysql_database: "arcaea".into(),
            mysql_charset: "utf8mb4".into(),
            mysql_unix_socket: None,
            mysql_connect_timeout: 10,
            mysql_auto_create_database: true,
            database_init_path: "./database/init/".into(),

            log_folder_path: "./log/".into(),

            game_login_rate_limit: "30/5 minutes".into(),
            api_login_rate_limit: "10/5 minutes".into(),
            game_register_ip_rate_limit: "10/1 day".into(),
            game_register_device_rate_limit: "3/1 day".into(),

            notification_expire_time: 3 * 60 * 1000,

            resend_api_key: String::new(),
            resend_from: String::new(),
            resend_api_url: "https://api.resend.com/emails".into(),
            bind_base_url: String::new(),
        }
    }
}

impl Config {
    /// Parse from a TOML file. Unknown keys are rejected to catch typos.
    pub fn from_file(path: &str) -> Result<Self, String> {
        if !Path::new(path).exists() {
            return Err(format!("config file not found: {path}"));
        }
        let text = std::fs::read_to_string(path).map_err(|e| format!("cannot read {path}: {e}"))?;
        let cfg: Config =
            toml::from_str(&text).map_err(|e| format!("config parse error in {path}: {e}"))?;
        Ok(cfg)
    }

    pub fn mysql_url(&self) -> String {
        format!(
            "mysql://{}:{}@{}:{}/{}",
            self.mysql_user,
            urlencode(&self.mysql_password),
            self.mysql_host,
            self.mysql_port,
            self.mysql_database
        )
    }

    /// Address for the main server to reach the link play server.
    /// Mirrors core/constant.py: LINKPLAY_HOST becomes 127.0.0.1 when
    /// the link play server runs in-process.
    pub fn linkplay_connect_host(&self) -> &str {
        if self.set_linkplay_server_as_sub_process {
            "127.0.0.1"
        } else {
            &self.linkplay_host
        }
    }
}

fn urlencode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

pub type ConfigMap = HashMap<String, serde_json::Value>;
