//! Content bundles (hot update), ported from core/bundle.py.

use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::OnceLock;

use parking_lot::RwLock;
use serde_json::{json, Map as JsonMap, Value};
use sqlx::{MySql, Transaction};

use crate::config::config;
use crate::error::{ArcError, ArcResult};
use crate::limiter::ArcLimiter;
use crate::util::{now_secs, rand_bytes};

pub type Conn<'a> = &'a mut Transaction<'static, MySql>;

pub const APP_VERSION_COMPARE_LEN: usize = 3;

#[derive(Debug, Clone)]
pub struct BundlePart {
    pub path: String, // relative path
    pub size: i64,
    pub url: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct ContentBundle {
    pub version: String,
    pub prev_version: String,
    pub app_version: String,
    pub uuid: String,
    pub part_num: i64,
    pub json_size: i64,
    pub json_path: String,
    pub bundle_parts: Vec<BundlePart>,
    pub json_url: Option<String>,
}

/// ContentBundle.parse_version (leading digits per dot-segment, missing → 0).
pub fn parse_version(version: &str) -> Vec<i64> {
    if version.is_empty() {
        return vec![0, 0, 0];
    }
    version
        .split('.')
        .map(|part| {
            let digits: String = part.chars().take_while(|c| c.is_ascii_digit()).collect();
            digits.parse().unwrap_or(0)
        })
        .collect()
}

/// ContentBundle.parse_app_version (first three components).
pub fn parse_app_version(version: &str) -> Vec<i64> {
    let mut v = parse_version(version);
    v.resize(APP_VERSION_COMPARE_LEN, 0);
    v.truncate(APP_VERSION_COMPARE_LEN);
    v
}

fn tuple_cmp(a: &[i64], b: &[i64]) -> std::cmp::Ordering {
    let n = a.len().max(b.len());
    for i in 0..n {
        let x = a.get(i).copied().unwrap_or(0);
        let y = b.get(i).copied().unwrap_or(0);
        match x.cmp(&y) {
            std::cmp::Ordering::Equal => continue,
            o => return o,
        }
    }
    std::cmp::Ordering::Equal
}

impl ContentBundle {
    pub fn version_tuple(&self) -> Vec<i64> {
        parse_version(&self.version)
    }

    pub fn app_version_key(&self) -> Vec<i64> {
        parse_app_version(&self.app_version)
    }

    pub fn from_json(json_data: &Value) -> Option<Self> {
        let version = json_data.get("versionNumber")?.as_str()?.to_string();
        let prev_version = json_data
            .get("previousVersionNumber")
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "0.0.0".into());
        let app_version = json_data
            .get("applicationVersionNumber")
            .and_then(|v| v.as_str())
            .unwrap_or("0.0.0")
            .to_string();
        let uuid = json_data
            .get("uuid")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let part_num = json_data
            .get("totalPartitions")
            .and_then(|v| v.as_i64())
            .unwrap_or(1);
        Some(Self {
            version,
            prev_version,
            app_version,
            uuid,
            part_num,
            ..Default::default()
        })
    }

    pub fn to_dict(&self) -> Value {
        let mut r = JsonMap::new();
        r.insert("contentBundleVersion".into(), json!(self.version));
        r.insert("appVersion".into(), json!(self.app_version));
        r.insert("jsonSize".into(), json!(self.json_size));
        if let Some(url) = &self.json_url {
            r.insert("jsonUrl".into(), json!(url));
            let parts: Vec<Value> = self
                .bundle_parts
                .iter()
                .map(|p| {
                    let mut part = JsonMap::new();
                    part.insert("bundleSize".into(), json!(p.size));
                    if let Some(u) = &p.url {
                        part.insert("bundleUrl".into(), json!(u));
                    }
                    Value::Object(part)
                })
                .collect();
            if !parts.is_empty() {
                r.insert("bundleParts".into(), json!(parts));
            }
        }
        Value::Object(r)
    }

    pub fn calculate_size(&mut self) {
        let root = PathBuf::from(&config().content_bundle_folder_path);
        self.json_size = std::fs::metadata(root.join(&self.json_path))
            .map(|m| m.len() as i64)
            .unwrap_or(0);
        for part in &mut self.bundle_parts {
            part.size = std::fs::metadata(root.join(&part.path))
                .map(|m| m.len() as i64)
                .unwrap_or(0);
        }
    }
}

// ============================ BundleParser ============================

static ALL_BUNDLES: OnceLock<RwLock<Vec<ContentBundle>>> = OnceLock::new();

fn all_bundles() -> &'static RwLock<Vec<ContentBundle>> {
    ALL_BUNDLES.get_or_init(|| RwLock::new(Vec::new()))
}

pub struct BundleParser;

impl BundleParser {
    /// BundleParser.parse
    pub async fn parse() -> ArcResult<()> {
        let root = PathBuf::from(&config().content_bundle_folder_path);
        let mut bundles: Vec<ContentBundle> = Vec::new();

        let mut dirs = vec![root.clone()];
        while let Some(dir) = dirs.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            let mut paths: Vec<PathBuf> = Vec::new();
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_dir() {
                    dirs.push(p);
                } else if p.extension().and_then(|e| e.to_str()) == Some("json") {
                    paths.push(p);
                }
            }
            paths.sort();
            for json_path in paths {
                let Ok(content) = std::fs::read_to_string(&json_path) else {
                    continue;
                };
                let Ok(data) = serde_json::from_str::<Value>(&content) else {
                    continue;
                };
                let mut x = match ContentBundle::from_json(&data) {
                    Some(b) => b,
                    None => continue,
                };
                let file_name = json_path
                    .file_name()
                    .and_then(|f| f.to_str())
                    .unwrap_or("")
                    .to_string();
                let stem = file_name.trim_end_matches(".json").to_string();
                x.json_path = json_path
                    .strip_prefix(&root)
                    .map(|p| p.to_string_lossy().replace('\\', "/"))
                    .unwrap_or(file_name.clone());

                let dir_path = json_path.parent().unwrap_or(std::path::Path::new("."));
                let single = dir_path.join(format!("{stem}.cb"));
                if single.is_file() {
                    x.bundle_parts.push(BundlePart {
                        path: single
                            .strip_prefix(&root)
                            .map(|p| p.to_string_lossy().replace('\\', "/"))
                            .unwrap_or_default(),
                        size: 0,
                        url: None,
                    });
                } else {
                    for part_idx in 0..x.part_num {
                        let part_path = dir_path.join(format!("{stem}_{part_idx}.cb"));
                        if !part_path.is_file() {
                            break;
                        }
                        x.bundle_parts.push(BundlePart {
                            path: part_path
                                .strip_prefix(&root)
                                .map(|p| p.to_string_lossy().replace('\\', "/"))
                                .unwrap_or_default(),
                            size: 0,
                            url: None,
                        });
                    }
                }

                if x.bundle_parts.is_empty() {
                    return Err(ArcError::new(format!(
                        "Bundle file(s) not found for: {}",
                        json_path.display()
                    )));
                }
                x.calculate_size();
                bundles.push(x);
            }
        }

        bundles.sort_by(|a, b| {
            tuple_cmp(&a.version_tuple(), &b.version_tuple())
                .then_with(|| a.app_version.cmp(&b.app_version))
        });
        *all_bundles().write() = bundles;
        Ok(())
    }

    pub fn re_init() {
        *all_bundles().write() = Vec::new();
        // parse() is async but purely file-based; do it synchronously here.
        let _ = futures::executor::block_on(Self::parse());
    }

    /// BundleParser.get_target_version
    pub fn get_target_version(app_ver: &str) -> String {
        let app_version = parse_app_version(app_ver);
        let bundles = all_bundles().read();
        let mut target: Option<&ContentBundle> = None;
        for x in bundles.iter() {
            if tuple_cmp(&x.app_version_key(), &app_version) == std::cmp::Ordering::Greater {
                continue;
            }
            match target {
                None => target = Some(x),
                Some(t) => {
                    if tuple_cmp(&x.version_tuple(), &t.version_tuple())
                        == std::cmp::Ordering::Greater
                    {
                        target = Some(x);
                    }
                }
            }
        }
        target
            .map(|t| t.version.clone())
            .unwrap_or_else(|| "0.0.0".into())
    }

    /// BundleParser.get_bundles
    pub fn get_bundles(app_ver: &str, b_ver: &str) -> Vec<ContentBundle> {
        let app_version = parse_app_version(app_ver);
        let b_version = parse_version(b_ver);
        all_bundles()
            .read()
            .iter()
            .filter(|x| {
                tuple_cmp(&x.app_version_key(), &app_version) != std::cmp::Ordering::Greater
                    && (b_ver.is_empty()
                        || tuple_cmp(&x.version_tuple(), &b_version) == std::cmp::Ordering::Greater)
            })
            .cloned()
            .collect()
    }
}

// ============================ BundleDownload ============================

fn bundle_limiter() -> &'static ArcLimiter {
    static L: OnceLock<ArcLimiter> = OnceLock::new();
    L.get_or_init(|| ArcLimiter::new(&config().bundle_download_times_limit, "bundle_download"))
}

pub struct BundleDownload<'a> {
    pub conn: Conn<'a>,
    pub client_app_version: Option<String>,
    pub client_bundle_version: Option<String>,
    pub device_id: Option<String>,
}

impl<'a> BundleDownload<'a> {
    pub fn new(conn: Conn<'a>) -> Self {
        Self {
            conn,
            client_app_version: None,
            client_bundle_version: None,
            device_id: None,
        }
    }

    pub fn set_client_info(
        &mut self,
        app_version: Option<String>,
        bundle_version: Option<String>,
        device_id: Option<String>,
    ) {
        self.client_app_version = app_version;
        self.client_bundle_version = bundle_version;
        self.device_id = device_id;
    }

    /// BundleDownload.get_bundle_list
    pub async fn get_bundle_list(&mut self, base_url: &str) -> ArcResult<Vec<Value>> {
        let bundles = BundleParser::get_bundles(
            self.client_app_version.as_deref().unwrap_or(""),
            self.client_bundle_version.as_deref().unwrap_or(""),
        );
        if bundles.is_empty() {
            return Ok(Vec::new());
        }

        let now = now_secs();
        let prefix = config().bundle_download_link_prefix.clone();
        let use_prefix = !prefix.is_empty();
        let prefix = if use_prefix && !prefix.ends_with('/') {
            format!("{prefix}/")
        } else {
            prefix
        };

        let mut sql_list: Vec<(String, String, i64, Option<String>)> = Vec::new();
        let mut out = Vec::new();
        for mut x in bundles {
            if use_prefix {
                x.json_url = Some(format!("{prefix}{}", x.json_path));
                for part in &mut x.bundle_parts {
                    part.url = Some(format!("{prefix}{}", part.path));
                }
            } else {
                let t1 = hex::encode(rand_bytes(64));
                x.json_url = Some(format!(
                    "{}/bundle_download/{}",
                    base_url.trim_end_matches('/'),
                    t1
                ));
                sql_list.push((t1, x.json_path.clone(), now, self.device_id.clone()));
                for part in &mut x.bundle_parts {
                    let t = hex::encode(rand_bytes(64));
                    part.url = Some(format!(
                        "{}/bundle_download/{}",
                        base_url.trim_end_matches('/'),
                        t
                    ));
                    sql_list.push((t, part.path.clone(), now, self.device_id.clone()));
                }
            }
            out.push(x.to_dict());
        }

        if !sql_list.is_empty() {
            self.clear_expired_token().await?;
            for (token, file_path, time, device) in sql_list {
                sqlx::query("insert into bundle_download_token values (?, ?, ?, ?)")
                    .bind(token)
                    .bind(file_path)
                    .bind(time)
                    .bind(device)
                    .execute(&mut **self.conn)
                    .await?;
            }
        }
        Ok(out)
    }

    /// BundleDownload.get_path_by_token
    pub async fn get_path_by_token(&mut self, token: &str, ip: &str) -> ArcResult<String> {
        let row: Option<(String, Option<i64>, Option<String>)> = sqlx::query_as(
            "select file_path, time, device_id from bundle_download_token where token = ?",
        )
        .bind(token)
        .fetch_optional(&mut **self.conn)
        .await?;
        let (file_path, create_time, device_id) =
            row.ok_or_else(|| ArcError::no_access("Invalid token.").status(403))?;

        let create_time = create_time.unwrap_or(0);
        if now_secs() - create_time > config().bundle_download_time_gap_limit {
            return Err(ArcError::no_access("Expired token.").status(403));
        }

        if file_path.ends_with(".cb") && !bundle_limiter().hit(ip) {
            return Err(ArcError::rate_limit(format!(
                "Too many content bundle downloads, IP: {ip}, DeviceID: {}",
                device_id.unwrap_or_default()
            ))
            .status(429));
        }
        Ok(file_path)
    }

    pub async fn clear_expired_token(&mut self) -> ArcResult<()> {
        static LAST_CLEANUP_SECS: AtomicI64 = AtomicI64::new(0);
        const CLEANUP_INTERVAL_SECS: i64 = 60;
        let now = now_secs();
        let last = LAST_CLEANUP_SECS.load(Ordering::Relaxed);
        if now - last < CLEANUP_INTERVAL_SECS
            || LAST_CLEANUP_SECS
                .compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed)
                .is_err()
        {
            return Ok(());
        }
        sqlx::query("delete from bundle_download_token where time < ?")
            .bind(now_secs() - config().bundle_download_time_gap_limit)
            .execute(&mut **self.conn)
            .await?;
        Ok(())
    }
}
