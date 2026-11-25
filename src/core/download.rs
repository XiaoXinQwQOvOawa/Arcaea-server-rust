//! Song download support, ported from core/download.py:
//! SonglistParser, md5 disk cache, UserDownload / DownloadList.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::OnceLock;

use parking_lot::RwLock;
use serde_json::{json, Map as JsonMap, Value};
use sqlx::{MySql, Transaction};

use crate::config::config;
use crate::error::{ArcError, ArcResult};
use crate::util::{file_md5, md5_str, now_secs, rand_bytes};

pub type Conn<'a> = &'a mut Transaction<'static, MySql>;

pub const SONG_FILE_NAMES: &[&str] = &[
    "0.aff",
    "1.aff",
    "2.aff",
    "3.aff",
    "4.aff",
    "base.ogg",
    "3.ogg",
    "video.mp4",
    "video_audio.ogg",
    "video_720.mp4",
    "video_1080.mp4",
];

#[derive(Default)]
pub struct SonglistData {
    pub has_songlist: bool,
    pub songs: HashMap<String, i64>, // song_id -> bitmap
    pub songs_with_idx: HashSet<String>,
    pub songs_without_idx: HashSet<String>,
    pub pack_info: HashMap<String, HashSet<String>>,
    pub free_songs: HashSet<String>,
    pub world_songs: HashSet<String>,
}

static SONGLIST: OnceLock<RwLock<SonglistData>> = OnceLock::new();

fn songlist() -> &'static RwLock<SonglistData> {
    SONGLIST.get_or_init(|| RwLock::new(SonglistData::default()))
}

pub fn has_songlist() -> bool {
    songlist().read().has_songlist
}

pub fn has_idx(song_id: &str) -> bool {
    let data = songlist().read();
    if !data.has_songlist {
        return true;
    }
    !data.songs_without_idx.contains(song_id)
}

/// SonglistParser.songs_without_idx (sorted copy).
pub fn songlist_songs_without_idx() -> Vec<String> {
    let mut v: Vec<String> = songlist()
        .read()
        .songs_without_idx
        .iter()
        .cloned()
        .collect();
    v.sort();
    v
}

pub fn score_table_for(song_id: &str) -> &'static str {
    if has_idx(song_id) {
        "best_score"
    } else {
        "unindexed_best_score"
    }
}

pub fn is_available_file(song_id: &str, file_name: &str) -> bool {
    let data = songlist().read();
    match data.songs.get(song_id) {
        None => SONG_FILE_NAMES.contains(&file_name),
        Some(rule) => SONG_FILE_NAMES
            .iter()
            .enumerate()
            .any(|(i, v)| *v == file_name && (rule & (1 << i)) != 0),
    }
}

/// SonglistParser.get_user_unlocks
pub fn get_user_unlocks(
    packs: &[String],
    singles: &[String],
    world_songs: &[String],
) -> HashSet<String> {
    let data = songlist().read();
    let mut r: HashSet<String> = HashSet::new();
    for p in packs {
        if let Some(ids) = data.pack_info.get(p) {
            r.extend(ids.iter().cloned());
        }
    }
    if let Some(single_pack) = data.pack_info.get("single") {
        for s in singles {
            if single_pack.contains(s) {
                r.insert(s.clone());
            }
        }
    }
    let world_set: HashSet<&String> = world_songs.iter().collect();
    for w in data.world_songs.iter() {
        if world_set.contains(w) {
            if let Some(stripped) = w.strip_suffix('3') {
                r.insert(stripped.to_string());
            } else {
                r.insert(w.clone());
            }
        }
    }
    r.extend(data.free_songs.iter().cloned());
    r
}

impl SonglistData {
    fn parse_one(song: &Value) -> HashMap<String, i64> {
        let Some(id) = song.get("id").and_then(|v| v.as_str()) else {
            return HashMap::new();
        };
        let mut r: i64 = 0;
        let force_remote = config().download_force_remote;
        let remote = song
            .get("remote_dl")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let difficulties = song
            .get("difficulties")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        if force_remote || remote {
            r |= 32;
            for d in &difficulties {
                let rating_class = d.get("ratingClass").and_then(|v| v.as_i64()).unwrap_or(-1);
                if rating_class == 3
                    && d.get("audioOverride")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false)
                {
                    r |= 64;
                }
                if rating_class >= 0 {
                    r |= 1 << rating_class;
                }
            }
        } else {
            for d in &difficulties {
                if d.get("ratingClass").and_then(|v| v.as_i64()) == Some(3) {
                    r |= 8;
                    if d.get("audioOverride")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false)
                    {
                        r |= 64;
                    }
                }
            }
        }
        for extra in song
            .get("additional_files")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default()
        {
            match extra.get("file_name").and_then(|v| v.as_str()) {
                Some("video.mp4") => r |= 128,
                Some("video_audio.ogg") => r |= 256,
                Some("video_720.mp4") => r |= 512,
                Some("video_1080.mp4") => r |= 1024,
                _ => {}
            }
        }
        let mut out = HashMap::new();
        out.insert(id.to_string(), r);
        out
    }

    fn parse_one_unlock(&mut self, song: &Value) {
        let (Some(id), Some(set), Some(purchase)) = (
            song.get("id").and_then(|v| v.as_str()),
            song.get("set").and_then(|v| v.as_str()),
            song.get("purchase").and_then(|v| v.as_str()),
        ) else {
            return;
        };
        if set == crate::constant::FREE_PACK_NAME {
            let has_byd = song
                .get("difficulties")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .any(|d| d.get("ratingClass").and_then(|v| v.as_i64()) == Some(3))
                })
                .unwrap_or(false);
            if has_byd {
                self.world_songs.insert(format!("{id}3"));
            }
            self.free_songs.insert(id.to_string());
            return;
        }
        if song
            .get("world_unlock")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
        {
            self.world_songs.insert(id.to_string());
        }
        if purchase.is_empty() {
            return;
        }
        self.pack_info
            .entry(set.to_string())
            .or_default()
            .insert(id.to_string());
    }
}

/// SonglistParser.parse
pub fn parse_songlist() {
    let path = &config().songlist_file_path;
    let mut new_data = SonglistData::default();
    let file = std::path::Path::new(path);
    if !file.is_file() {
        *songlist().write() = new_data;
        return;
    }
    let content = match std::fs::read_to_string(file) {
        Ok(c) => c,
        Err(_) => {
            *songlist().write() = new_data;
            return;
        }
    };
    let parsed: Value = serde_json::from_str(&content).unwrap_or(Value::Null);
    let songs = parsed
        .get("songs")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    new_data.has_songlist = true;
    for s in &songs {
        for (k, v) in SonglistData::parse_one(s) {
            new_data.songs.insert(k, v);
        }
        new_data.parse_one_unlock(s);
        if let Some(id) = s.get("id").and_then(|v| v.as_str()) {
            if s.get("idx").is_some() {
                new_data.songs_with_idx.insert(id.to_string());
                new_data.songs_without_idx.remove(id);
            } else if !new_data.songs_with_idx.contains(id) {
                new_data.songs_without_idx.insert(id.to_string());
            }
        }
    }
    *songlist().write() = new_data;
}

// ============================ md5 cache ============================

#[derive(Default)]
pub struct Md5Cache {
    pub entries: HashMap<(String, String), (i64, i64, String)>, // (mtime_ns, size, md5)
    pub loaded: bool,
    pub dirty: bool,
    pub last_save: i64,
    pub file_name_cache: HashMap<String, Vec<String>>,
    pub song_ids_cache: Option<Vec<String>>,
}

static MD5_CACHE: OnceLock<RwLock<Md5Cache>> = OnceLock::new();

fn md5_cache() -> &'static RwLock<Md5Cache> {
    MD5_CACHE.get_or_init(|| RwLock::new(Md5Cache::default()))
}

fn mtime_ns(meta: &std::fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos() as i64)
        .unwrap_or(0)
}

fn load_song_md5_cache() {
    let mut cache = md5_cache().write();
    if cache.loaded {
        return;
    }
    let path = &config().song_md5_cache_path;
    if let Ok(content) = std::fs::read_to_string(path) {
        if let Ok(data) = serde_json::from_str::<Value>(&content) {
            if let Some(obj) = data.as_object() {
                for (k, v) in obj {
                    if let Some((song_id, file_name)) = k.rsplit_once('/') {
                        let arr = match v.as_array() {
                            Some(a) => a,
                            None => continue,
                        };
                        let mtime = arr.first().and_then(|x| x.as_i64()).unwrap_or(0);
                        let size = arr.get(1).and_then(|x| x.as_i64()).unwrap_or(0);
                        let md5 = arr
                            .get(2)
                            .and_then(|x| x.as_str())
                            .unwrap_or("")
                            .to_string();
                        cache.entries.insert(
                            (song_id.to_string(), file_name.to_string()),
                            (mtime, size, md5),
                        );
                    }
                }
            }
        }
    }
    cache.loaded = true;
}

pub fn save_song_md5_cache(force: bool) {
    let now = now_secs();
    let snapshot = {
        let mut cache = md5_cache().write();
        if (!cache.dirty && !force) || (!force && now - cache.last_save < 60) {
            return;
        }
        let mut map = JsonMap::new();
        for ((song_id, file_name), (mtime, size, md5)) in cache.entries.iter() {
            map.insert(format!("{song_id}/{file_name}"), json!([mtime, size, md5]));
        }
        cache.dirty = false;
        cache.last_save = now;
        Value::Object(map)
    };
    let path = &config().song_md5_cache_path;
    if let Some(parent) = std::path::Path::new(path).parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let tmp = format!("{path}.tmp");
    if std::fs::write(&tmp, snapshot.to_string()).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

/// get_song_file_md5 (with disk-backed cache).
pub fn get_song_file_md5(song_id: &str, file_name: &str) -> Option<String> {
    let path = std::path::Path::new(&config().song_file_folder_path)
        .join(song_id)
        .join(file_name);
    let meta = std::fs::metadata(&path).ok()?;
    let (mtime, size) = (mtime_ns(&meta), meta.len() as i64);
    load_song_md5_cache();

    {
        let cache = md5_cache().read();
        if let Some((m, s, md5)) = cache
            .entries
            .get(&(song_id.to_string(), file_name.to_string()))
        {
            if *m == mtime && *s == size {
                return Some(md5.clone());
            }
        }
    }

    let digest = file_md5(&path).ok()?;
    {
        let mut cache = md5_cache().write();
        cache.entries.insert(
            (song_id.to_string(), file_name.to_string()),
            (mtime, size, digest.clone()),
        );
        cache.dirty = true;
    }
    save_song_md5_cache(false);
    Some(digest)
}

/// DownloadList.get_one_song_file_names (cached).
pub fn get_one_song_file_names(song_id: &str) -> Vec<String> {
    {
        let cache = md5_cache().read();
        if let Some(v) = cache.file_name_cache.get(song_id) {
            return v.clone();
        }
    }
    let dir = std::path::Path::new(&config().song_file_folder_path).join(song_id);
    let mut names = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if e.path().is_file() && is_available_file(song_id, &name) {
                names.push(name);
            }
        }
    }
    names.sort();
    md5_cache()
        .write()
        .file_name_cache
        .insert(song_id.to_string(), names.clone());
    names
}

/// DownloadList.get_all_song_ids (cached).
pub fn get_all_song_ids() -> Vec<String> {
    {
        let cache = md5_cache().read();
        if let Some(v) = &cache.song_ids_cache {
            return v.clone();
        }
    }
    let mut ids = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&config().song_file_folder_path) {
        for e in entries.flatten() {
            if e.path().is_dir() {
                ids.push(e.file_name().to_string_lossy().to_string());
            }
        }
    }
    ids.sort();
    md5_cache().write().song_ids_cache = Some(ids.clone());
    ids
}

/// DownloadList.clear_all_cache
pub fn clear_all_cache() {
    let mut cache = md5_cache().write();
    cache.entries.clear();
    cache.loaded = false;
    cache.dirty = false;
    cache.file_name_cache.clear();
    cache.song_ids_cache = None;
    drop(cache);
    *songlist().write() = SonglistData::default();
}

/// DownloadList.initialize_cache: parse songlist + pre-calculate md5.
pub async fn initialize_song_cache() -> ArcResult<()> {
    parse_songlist();
    if config().song_file_hash_pre_calculate {
        for song_id in get_all_song_ids() {
            for file_name in get_one_song_file_names(&song_id) {
                let _ = get_song_file_md5(&song_id, &file_name);
            }
        }
        save_song_md5_cache(true);
    }
    Ok(())
}

// ============================ UserDownload ============================

#[derive(Debug, Clone, Default)]
pub struct UserDownload {
    pub user_id: i64,
    pub song_id: String,
    pub file_name: String,
    pub token: Option<String>,
    pub token_time: Option<i64>,
}

impl UserDownload {
    /// UserDownload.select_for_check: look up user/time by token.
    pub async fn select_for_check(&mut self, conn: Conn<'_>) -> ArcResult<()> {
        let row: Option<(i64, Option<i64>)> = sqlx::query_as(
            "select user_id, time from download_token where song_id=? and file_name=? and token = ? limit 1",
        )
        .bind(&self.song_id)
        .bind(&self.file_name)
        .bind(self.token.clone().unwrap_or_default())
        .fetch_optional(&mut **conn)
        .await?;
        let Some((user_id, time)) = row else {
            return Err(ArcError::no_access(format!(
                "The token `{}` is not valid.",
                self.token.clone().unwrap_or_default()
            )));
        };
        self.user_id = user_id;
        self.token_time = Some(time.unwrap_or(0));
        Ok(())
    }

    pub fn is_valid(&self) -> bool {
        match self.token_time {
            Some(t) => now_secs() - t <= config().download_time_gap_limit,
            None => false,
        }
    }

    pub fn generate_token(&mut self) {
        self.token_time = Some(now_secs());
        let mut input = format!(
            "{}{}{}{}",
            self.user_id,
            self.song_id,
            self.file_name,
            self.token_time.unwrap_or(0)
        );
        input.push_str(&hex::encode(rand_bytes(8)));
        self.token = Some(md5_str(&input));
    }

    /// UserDownload.url
    pub fn url(&mut self, base_url: &str) -> String {
        if self.token.is_none() {
            self.generate_token();
        }
        let prefix = &config().download_link_prefix;
        if !prefix.is_empty() {
            let mut prefix = prefix.clone();
            if !prefix.ends_with('/') {
                prefix.push('/');
            }
            return format!(
                "{}{}/{}?t={}",
                prefix,
                self.song_id,
                self.file_name,
                self.token.clone().unwrap_or_default()
            );
        }
        format!(
            "{}/download/{}/{}?t={}",
            base_url.trim_end_matches('/'),
            self.song_id,
            self.file_name,
            self.token.clone().unwrap_or_default()
        )
    }

    pub fn hash(&self) -> Option<String> {
        get_song_file_md5(&self.song_id, &self.file_name)
    }
}

// ============================ DownloadList ============================

static LAST_CLEANUP_SECS: AtomicI64 = AtomicI64::new(0);
const CLEANUP_INTERVAL_SECS: i64 = 60;

fn take_cleanup_slot() -> bool {
    let now = now_secs();
    let last = LAST_CLEANUP_SECS.load(Ordering::Relaxed);
    now - last >= CLEANUP_INTERVAL_SECS
        && LAST_CLEANUP_SECS
            .compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed)
            .is_ok()
}

#[derive(Debug, Default)]
pub struct DownloadList {
    pub user_id: i64,
    pub song_ids: Vec<String>,
    pub url_flag: bool,
    pub downloads: Vec<UserDownload>,
    pub urls: Value,
}

impl DownloadList {
    pub async fn clear_download_token(&self, conn: Conn<'_>) -> ArcResult<()> {
        // Cleanup is housekeeping only (expiry is enforced on read), so it is
        // throttled: concurrent download requests would otherwise all scan the
        // same expired range and serialize on each other's row locks.
        if !take_cleanup_slot() {
            return Ok(());
        }
        sqlx::query("delete from download_token where time<?")
            .bind(now_secs() - config().download_time_gap_limit)
            .execute(&mut **conn)
            .await?;
        Ok(())
    }

    pub async fn insert_download_tokens(&self, conn: Conn<'_>) -> ArcResult<()> {
        // One multi-row REPLACE per chunk instead of one round-trip per file:
        // a full-songlist request produces thousands of rows, and this runs
        // inside the same transaction as the cleanup DELETE.
        const CHUNK: usize = 200;
        for chunk in self.downloads.chunks(CHUNK) {
            let placeholders = vec!["(?,?,?,?,?)"; chunk.len()].join(",");
            let sql = format!("replace into download_token values{placeholders}");
            let mut q = sqlx::query(&sql);
            for x in chunk {
                q = q
                    .bind(x.user_id)
                    .bind(&x.song_id)
                    .bind(&x.file_name)
                    .bind(x.token.clone().unwrap_or_default())
                    .bind(x.token_time.unwrap_or(0));
            }
            q.execute(&mut **conn).await?;
        }
        Ok(())
    }

    fn add_one_song(&mut self, song_id: &str, base_url: &str) {
        let mut re = JsonMap::new();
        for file_name in get_one_song_file_names(song_id) {
            let mut x = UserDownload {
                user_id: self.user_id,
                song_id: song_id.to_string(),
                file_name: file_name.clone(),
                ..Default::default()
            };
            let checksum = x.hash().unwrap_or_default();
            let url = if self.url_flag {
                Some(x.url(base_url))
            } else {
                None
            };

            match file_name.as_str() {
                "base.ogg" => {
                    let mut audio = re
                        .get("audio")
                        .and_then(|v| v.as_object())
                        .cloned()
                        .unwrap_or_default();
                    audio.insert("checksum".into(), json!(checksum));
                    if let Some(u) = &url {
                        audio.insert("url".into(), json!(u));
                    }
                    re.insert("audio".into(), Value::Object(audio));
                }
                "3.ogg" => {
                    let mut audio = re
                        .get("audio")
                        .and_then(|v| v.as_object())
                        .cloned()
                        .unwrap_or_default();
                    let mut entry = JsonMap::new();
                    entry.insert("checksum".into(), json!(checksum));
                    if let Some(u) = &url {
                        entry.insert("url".into(), json!(u));
                    }
                    audio.insert("3".into(), Value::Object(entry));
                    re.insert("audio".into(), Value::Object(audio));
                }
                "video.mp4" | "video_audio.ogg" | "video_720.mp4" | "video_1080.mp4" => {
                    let mut list = re
                        .get("additional_files")
                        .and_then(|v| v.as_array())
                        .cloned()
                        .unwrap_or_default();
                    let mut entry = JsonMap::new();
                    entry.insert("checksum".into(), json!(checksum));
                    if let Some(u) = &url {
                        entry.insert("url".into(), json!(u));
                    }
                    entry.insert("file_name".into(), json!(file_name));
                    list.push(Value::Object(entry));
                    re.insert("additional_files".into(), json!(list));
                }
                other => {
                    let mut chart = re
                        .get("chart")
                        .and_then(|v| v.as_object())
                        .cloned()
                        .unwrap_or_default();
                    let key: String = other.chars().take(1).collect();
                    let mut entry = JsonMap::new();
                    entry.insert("checksum".into(), json!(checksum));
                    if let Some(u) = &url {
                        entry.insert("url".into(), json!(u));
                    }
                    chart.insert(key, Value::Object(entry));
                    re.insert("chart".into(), Value::Object(chart));
                }
            }
            self.downloads.push(x);
        }
        if !re.is_empty() {
            if let Some(urls) = self.urls.as_object_mut() {
                urls.insert(song_id.to_string(), Value::Object(re));
            } else {
                let mut m = JsonMap::new();
                m.insert(song_id.to_string(), Value::Object(re));
                self.urls = Value::Object(m);
            }
        }
    }

    /// DownloadList.add_songs
    pub async fn add_songs(
        &mut self,
        conn: Conn<'_>,
        song_ids: Vec<String>,
        base_url: &str,
        user_packs: &[String],
        user_singles: &[String],
        user_world_songs: &[String],
    ) -> ArcResult<()> {
        if !song_ids.is_empty() {
            self.song_ids = song_ids;
        }

        if self.song_ids.is_empty() {
            self.song_ids = get_all_song_ids();
            if config().download_forbid_when_no_item && has_songlist() {
                let unlocked = get_user_unlocks(user_packs, user_singles, user_world_songs);
                self.song_ids.retain(|id| unlocked.contains(id));
            }
            for i in self.song_ids.clone() {
                self.add_one_song(&i, base_url);
            }
        } else {
            if config().download_forbid_when_no_item && has_songlist() {
                let unlocked = get_user_unlocks(user_packs, user_singles, user_world_songs);
                self.song_ids.retain(|id| unlocked.contains(id));
            }
            for i in self.song_ids.clone() {
                if std::path::Path::new(&config().song_file_folder_path)
                    .join(&i)
                    .is_dir()
                {
                    self.add_one_song(&i, base_url);
                }
            }
        }

        if self.url_flag {
            self.clear_download_token(conn).await?;
            self.insert_download_tokens(conn).await?;
        }
        Ok(())
    }
}

// ============================ DownloadManager URL helpers ============================

pub fn join_url_path(prefix: &str, file_path: &str) -> String {
    let p = prefix.trim_end_matches('/');
    let f = file_path.trim_start_matches('/');
    format!("{p}/{f}")
}

/// Nginx secure_link URL for remote download mode.
pub fn nginx_secure_link_url(file_path: &str, is_bundle: bool) -> ArcResult<String> {
    let options = config()
        .remote_download_options
        .nginx
        .clone()
        .ok_or_else(|| ArcError::config_error("Nginx secure link is not configured."))?;
    let (prefix, host) = if is_bundle {
        (
            options.bundle_download_link_prefix.clone(),
            options.bundle_download_link_host.clone(),
        )
    } else {
        (
            options.download_link_prefix.clone(),
            options.download_link_host.clone(),
        )
    };
    if prefix.is_empty() || host.is_empty() || options.secret_key.is_empty() {
        return Err(ArcError::config_error(
            "Nginx secure link is not properly configured.",
        ));
    }
    let expire = if is_bundle {
        config().bundle_download_time_gap_limit
    } else {
        config().download_time_gap_limit
    };
    let expires = now_secs() + expire;
    let path = join_url_path(&prefix, file_path);
    let raw = format!("{expires}|{path} {secret}", secret = options.secret_key);
    let md5 = crate::util::secure_link_md5(&raw);
    Ok(format!(
        "{}{}?md5={md5}&expires={expires}",
        host.trim_end_matches('/'),
        path
    ))
}

/// S3 is intentionally unsupported in the Rust port.
pub fn unsupported_remote_mode(mode: &str) -> ArcError {
    ArcError::config_error(format!("Remote download mode `{mode}` is not supported."))
}

#[allow(dead_code)]
fn _touch(_: PathBuf) {}
