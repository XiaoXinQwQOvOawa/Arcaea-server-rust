//! Link Play client (main server -> link play server over AES-GCM TCP),
//! ported from core/linkplay.py.

use std::sync::OnceLock;

use parking_lot::Mutex;
use serde_json::{json, Value};
use sqlx::{MySql, Transaction};

use crate::config::config;
use crate::constant::{
    LINKPLAY_MATCH_GET_ROOMS_INTERVAL_SECS, LINKPLAY_MATCH_MEMORY_CLEAN_INTERVAL_SECS,
    LINKPLAY_MATCH_PTT_ABS, LINKPLAY_MATCH_TIMEOUT_SECS, LINKPLAY_MATCH_UNLOCK_MIN,
    LINKPLAY_TCP_MAX_LENGTH, LINKPLAY_TIMEOUT_SECS, LINKPLAY_UNLOCK_LENGTH,
};
use crate::error::{ArcError, ArcResult};
use crate::util::{aes_gcm_128_decrypt, aes_gcm_128_encrypt, b64_decode, b64_encode};

use super::user::UserInfo;

pub type Conn<'a> = &'a mut Transaction<'static, MySql>;

/// get_song_unlock: client_song_map {song_id: [bool; 5]} -> 1024-byte bitmap.
pub fn get_song_unlock(client_song_map: &Value) -> Vec<u8> {
    let mut unlock = vec![0u8; LINKPLAY_UNLOCK_LENGTH];
    let Some(map) = client_song_map.as_object() else {
        return unlock;
    };
    for (k, v) in map {
        let song_index: i64 = k.parse().unwrap_or(-1);
        let Some(arr) = v.as_array() else { continue };
        for i in 0..5usize {
            let truthy = arr
                .get(i)
                .map(|x| match x {
                    Value::Bool(b) => *b,
                    Value::Number(n) => n.as_i64().unwrap_or(0) != 0,
                    Value::String(s) => !s.is_empty() && s != "false" && s != "0",
                    Value::Null => false,
                    _ => true,
                })
                .unwrap_or(false);
            if !truthy || song_index < 0 {
                continue;
            }
            let index = song_index * 5 + i as i64;
            if index >= (LINKPLAY_UNLOCK_LENGTH * 8) as i64 {
                continue;
            }
            unlock[(index / 8) as usize] |= 1 << (index % 8);
        }
    }
    unlock
}

pub fn unlock_bits(unlock: &[u8]) -> usize {
    unlock.iter().map(|b| b.count_ones() as usize).sum()
}

#[derive(Debug, Clone, Default)]
pub struct Room {
    pub room_id: i64,
    pub room_code: String,
    pub song_unlock: Vec<u8>,
    pub share_token: String,
}

impl Room {
    pub fn to_dict(&self) -> Value {
        json!({
            "roomId": self.room_id.to_string(),
            "roomCode": self.room_code,
            "orderedAllowedSongs": b64_encode(&self.song_unlock),
            "shareToken": self.share_token,
        })
    }
}

#[derive(Debug, Clone, Default)]
pub struct Player {
    pub user_id: i64,
    pub name: String,
    pub rating_ptt_real: f64,
    pub is_hide_rating: bool,

    pub player_id: i64,
    pub token: i64,
    pub key: Vec<u8>,
    pub song_unlock: Vec<u8>,

    pub match_times: Option<i64>,
    pub last_match_timestamp: f64,
    pub match_room: Option<Room>,
}

impl Player {
    pub fn rating_ptt(&self) -> i64 {
        (self.rating_ptt_real * 1000.0).round() as i64
    }

    pub async fn from_user(conn: Conn<'_>, user_id: i64) -> ArcResult<Self> {
        let mut u = UserInfo::new(user_id);
        u.select_user_about_link_play(conn).await?;
        Ok(Self {
            user_id,
            name: u.name,
            rating_ptt_real: u.rating_ptt_real,
            is_hide_rating: u.is_hide_rating,
            song_unlock: vec![0u8; LINKPLAY_UNLOCK_LENGTH],
            ..Default::default()
        })
    }

    pub fn set_client_song_map(&mut self, client_song_map: &Value) {
        let entries = client_song_map.as_object().map(|m| m.len()).unwrap_or(0);
        self.song_unlock = get_song_unlock(client_song_map);
        log::debug!(
            "LinkPlay clientSongMap entries={entries}, unlock_bits={}",
            unlock_bits(&self.song_unlock)
        );
    }

    pub fn calc_available_chart_num(&self, song_unlock: &[u8]) -> usize {
        let mut s = 0usize;
        for (i, b) in self.song_unlock.iter().enumerate() {
            let other = song_unlock.get(i).copied().unwrap_or(0);
            let and = b & other;
            for j in 0..8 {
                if and & (1 << j) != 0 {
                    s += 1;
                }
            }
        }
        s
    }

    pub fn to_dict(&self) -> Value {
        json!({
            "userId": self.user_id,
            "playerId": self.player_id.to_string(),
            "token": self.token.to_string(),
            "key": b64_encode(&self.key),
        })
    }
}

fn tcp_aes_key() -> Vec<u8> {
    let mut key = config().linkplay_tcp_secret_key.as_bytes().to_vec();
    key.resize(16, 0);
    key.truncate(16);
    key
}

#[derive(Default)]
pub struct RemoteMultiPlayer {
    pub user: Player,
    pub room: Room,
    pub data_recv: Value,
}

impl RemoteMultiPlayer {
    fn connect_addr(&self) -> String {
        let cfg = config();
        format!("{}:{}", cfg.linkplay_connect_host(), cfg.linkplay_tcp_port)
    }

    async fn tcp(&self, data: Vec<u8>) -> ArcResult<Vec<u8>> {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let addr = self.connect_addr();
        let timeout = std::time::Duration::from_secs(LINKPLAY_TIMEOUT_SECS);
        let mut stream = tokio::time::timeout(timeout, tokio::net::TcpStream::connect(&addr))
            .await
            .map_err(|_| {
                ArcError::timeout("Timeout when connecting to link play server.".to_string())
                    .status(400)
            })?
            .map_err(|e| ArcError::new(format!("Link play connect failed: {e}")).status(400))?;

        stream
            .write_all(&data)
            .await
            .map_err(|e| ArcError::new(format!("Link play send failed: {e}")).status(400))?;

        let result = tokio::time::timeout(timeout, async {
            let mut len_buf = [0u8; 8];
            stream.read_exact(&mut len_buf).await?;
            let cipher_len = u64::from_le_bytes(len_buf) as usize;
            if cipher_len > LINKPLAY_TCP_MAX_LENGTH {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "Too long body from link play server",
                ));
            }
            let mut iv = [0u8; 12];
            stream.read_exact(&mut iv).await?;
            let mut tag = [0u8; 16];
            stream.read_exact(&mut tag).await?;
            let mut ciphertext = vec![0u8; cipher_len];
            stream.read_exact(&mut ciphertext).await?;
            Ok::<_, std::io::Error>((iv, tag, ciphertext))
        })
        .await
        .map_err(|_| {
            ArcError::timeout("Timeout when waiting for data from link play server.").status(400)
        })?;

        let (iv, tag, ciphertext) =
            result.map_err(|e| ArcError::new(format!("Link play recv failed: {e}")).status(400))?;
        aes_gcm_128_decrypt(&tcp_aes_key(), b"", &iv, &ciphertext, &tag)
            .map_err(|e| ArcError::new(format!("Link play decrypt failed: {e}")).status(400))
    }

    /// data_swap: encrypt JSON, send auth + frame, parse reply envelope.
    pub async fn data_swap(&mut self, data: Value) -> ArcResult<Value> {
        let endpoint = data
            .get("endpoint")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        log::debug!("LinkPlay request `{endpoint}`: {}", Self::summarize_payload(&data));
        let plaintext = serde_json::to_vec(&data)?;
        let encrypted = aes_gcm_128_encrypt(&tcp_aes_key(), &plaintext, b"");
        let mut send = config().linkplay_authentication.as_bytes().to_vec();
        send.extend_from_slice(&(encrypted.ciphertext.len() as u64).to_le_bytes());
        send.extend_from_slice(&encrypted.iv);
        send.extend_from_slice(&encrypted.tag);
        send.extend_from_slice(&encrypted.ciphertext);

        let recv = self.tcp(send).await?;
        let recv: Value = serde_json::from_slice(&recv)?;
        self.data_recv = recv.clone();

        let code = recv.get("code").and_then(|v| v.as_i64()).unwrap_or(0);
        if code != 0 {
            log::warn!("LinkPlay request `{endpoint}` failed with code {code}");
            return Err(ArcError::new("Link Play error")
                .with_code(code as i32)
                .status(400));
        }
        log::debug!("LinkPlay request `{endpoint}` ok");
        Ok(recv)
    }

    fn summarize_payload(data: &Value) -> String {
        let mut parts = Vec::new();
        for key in ["name", "room_code", "share_token"] {
            if let Some(v) = data.get("data").and_then(|d| d.get(key)) {
                parts.push(format!("{key}={v}"));
            }
        }
        if let Some(v) = data.get("data").and_then(|d| d.get("token")) {
            parts.push(format!("token={v}"));
        }
        if let Some(v) = data.get("data").and_then(|d| d.get("match_times")) {
            parts.push(format!("match_times={v}"));
        }
        if let Some(v) = data.get("data").and_then(|d| d.get("song_unlock")) {
            if let Some(s) = v.as_str() {
                parts.push(format!("song_unlock_b64={}", s.len()));
            }
        }
        parts.join(" ")
    }

    fn apply_room_response(&mut self, x: &Value, keep_song_unlock: Vec<u8>) {
        self.room = Room {
            room_code: x
                .get("room_code")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            room_id: x
                .get("room_id")
                .and_then(|v| v.as_str())
                .and_then(|s| s.parse().ok())
                .or_else(|| x.get("room_id").and_then(|v| v.as_i64()))
                .unwrap_or(0),
            song_unlock: x
                .get("song_unlock")
                .and_then(|v| v.as_str())
                .map(|s| b64_decode(s).unwrap_or_else(|_| keep_song_unlock.clone()))
                .unwrap_or(keep_song_unlock),
            share_token: x
                .get("share_token")
                .and_then(|v| v.as_str())
                .unwrap_or("abcde12345")
                .to_string(),
        };
        // update_room's reply has no `token`; the original keeps the token it
        // sent instead of resetting it to 0.
        if let Some(token) = x.get("token").and_then(|v| {
            v.as_str()
                .and_then(|s| s.parse().ok())
                .or_else(|| v.as_i64())
        }) {
            self.user.token = token;
        }
        self.user.key = x
            .get("key")
            .and_then(|v| v.as_str())
            .and_then(|s| b64_decode(s).ok())
            .unwrap_or_default();
        self.user.player_id = x
            .get("player_id")
            .and_then(|v| v.as_str())
            .and_then(|s| s.parse().ok())
            .or_else(|| x.get("player_id").and_then(|v| v.as_i64()))
            .unwrap_or(0);
    }

    /// RemoteMultiPlayer.create_room
    pub async fn create_room(&mut self, user: &Player) -> ArcResult<()> {
        self.user = user.clone();
        let resp = self
            .data_swap(json!({
                "endpoint": "create_room",
                "data": {
                    "name": self.user.name,
                    "song_unlock": b64_encode(&self.user.song_unlock),
                    "rating_ptt": self.user.rating_ptt(),
                    "is_hide_rating": self.user.is_hide_rating,
                    "match_times": self.user.match_times,
                }
            }))
            .await?;
        let data = resp.get("data").cloned().unwrap_or(Value::Null);
        let song_unlock = self.user.song_unlock.clone();
        self.apply_room_response(&data, song_unlock);
        log::info!(
            "LinkPlay create_room ok: room `{}` (id {}), player {} token {}, unlock_bits {}",
            self.room.room_code,
            self.room.room_id,
            self.user.player_id,
            self.user.token,
            unlock_bits(&self.room.song_unlock)
        );
        Ok(())
    }

    /// RemoteMultiPlayer.join_room
    pub async fn join_room(&mut self, room_code: &str, user: &Player) -> ArcResult<()> {
        self.user = user.clone();
        let resp = self
            .data_swap(json!({
                "endpoint": "join_room",
                "data": {
                    "name": self.user.name,
                    "song_unlock": b64_encode(&self.user.song_unlock),
                    "room_code": room_code,
                    "rating_ptt": self.user.rating_ptt(),
                    "is_hide_rating": self.user.is_hide_rating,
                    "match_times": self.user.match_times,
                }
            }))
            .await?;
        let data = resp.get("data").cloned().unwrap_or(Value::Null);
        self.apply_room_response(&data, Vec::new());
        log::info!(
            "LinkPlay join_room ok: room `{}` (id {}), player {} token {}, unlock_bits {}",
            self.room.room_code,
            self.room.room_id,
            self.user.player_id,
            self.user.token,
            unlock_bits(&self.room.song_unlock)
        );
        Ok(())
    }

    /// RemoteMultiPlayer.update_room
    pub async fn update_room(&mut self, user: &Player) -> ArcResult<()> {
        self.user = user.clone();
        let resp = self
            .data_swap(json!({
                "endpoint": "update_room",
                "data": {
                    "token": self.user.token,
                    "rating_ptt": self.user.rating_ptt(),
                    "is_hide_rating": self.user.is_hide_rating,
                }
            }))
            .await?;
        let data = resp.get("data").cloned().unwrap_or(Value::Null);
        self.apply_room_response(&data, Vec::new());
        log::debug!(
            "LinkPlay update_room ok: room `{}` (id {}), player {} token {}",
            self.room.room_code,
            self.room.room_id,
            self.user.player_id,
            self.user.token
        );
        Ok(())
    }

    pub async fn get_rooms(&mut self, offset: i64, limit: i64) -> ArcResult<Value> {
        let resp = self
            .data_swap(json!({
                "endpoint": "get_rooms",
                "data": {"offset": offset, "limit": limit}
            }))
            .await?;
        Ok(resp.get("data").cloned().unwrap_or(Value::Null))
    }

    pub async fn select_room(
        &mut self,
        room_code: Option<&str>,
        share_token: Option<&str>,
    ) -> ArcResult<Value> {
        let resp = self
            .data_swap(json!({
                "endpoint": "select_room",
                "data": {"room_code": room_code, "share_token": share_token}
            }))
            .await?;
        Ok(resp.get("data").cloned().unwrap_or(Value::Null))
    }

    pub async fn get_match_rooms(&mut self) -> ArcResult<Value> {
        let resp = self
            .data_swap(json!({
                "endpoint": "get_match_rooms",
                "data": {"limit": 100}
            }))
            .await?;
        Ok(resp.get("data").cloned().unwrap_or(Value::Null))
    }

    pub fn to_dict(&self) -> Value {
        let mut r = self.room.to_dict();
        if let Value::Object(ref mut map) = r {
            if let Value::Object(user_map) = self.user.to_dict() {
                for (k, v) in user_map {
                    map.insert(k, v);
                }
            }
        }
        r
    }
}

// ============================ MatchStore ============================

struct MatchState {
    room_cache: Vec<Value>,
    player_queue: std::collections::HashMap<i64, Player>,
    last_get_rooms_timestamp: f64,
    last_memory_clean_timestamp: f64,
}

static MATCH_STATE: OnceLock<Mutex<MatchState>> = OnceLock::new();

fn match_state() -> &'static Mutex<MatchState> {
    MATCH_STATE.get_or_init(|| {
        Mutex::new(MatchState {
            room_cache: Vec::new(),
            player_queue: std::collections::HashMap::new(),
            last_get_rooms_timestamp: 0.0,
            last_memory_clean_timestamp: 0.0,
        })
    })
}

fn now_f64() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

pub struct MatchStore;

impl MatchStore {
    pub fn init_player(player: Player) {
        let mut state = match_state().lock();
        let mut p = player;
        p.match_times = Some(0);
        p.last_match_timestamp = now_f64();
        state.player_queue.insert(p.user_id, p);
    }

    pub fn clear_player(user_id: i64) {
        match_state().lock().player_queue.remove(&user_id);
    }

    fn clean_room_cache(state: &mut MatchState) {
        state.room_cache.clear();
        state.last_get_rooms_timestamp = 0.0;
    }

    fn memory_clean(state: &mut MatchState) {
        let now = now_f64();
        if now - state.last_memory_clean_timestamp
            < LINKPLAY_MATCH_MEMORY_CLEAN_INTERVAL_SECS as f64
        {
            return;
        }
        state.last_memory_clean_timestamp = now;
        let timeout = LINKPLAY_MATCH_TIMEOUT_SECS as f64;
        let stale: Vec<i64> = state
            .player_queue
            .iter()
            .filter(|(_, p)| now - p.last_match_timestamp > timeout)
            .map(|(id, _)| *id)
            .collect();
        for id in stale {
            state.player_queue.remove(&id);
        }
    }

    /// MatchStore.match — returns a dict on match, None while waiting.
    pub async fn match_player(user_id: i64) -> ArcResult<Option<Value>> {
        let player = {
            let mut state = match_state().lock();
            Self::memory_clean(&mut state);
            state.player_queue.get(&user_id).cloned()
        };
        let Some(player) = player else {
            return Err(
                ArcError::new(format!("User `{user_id}` not found in match queue.")).with_code(999),
            );
        };

        // already matched into room: second person joins
        if let Some(room) = player.match_room.clone() {
            let mut remote = RemoteMultiPlayer::default();
            remote.join_room(&room.room_code, &player).await?;
            Self::clear_player(user_id);
            return Ok(Some(remote.to_dict()));
        }

        // refresh room cache
        let now = now_f64();
        let need_refresh = {
            let state = match_state().lock();
            now - state.last_get_rooms_timestamp >= LINKPLAY_MATCH_GET_ROOMS_INTERVAL_SECS as f64
        };
        if need_refresh {
            let mut remote = RemoteMultiPlayer::default();
            let rooms = remote.get_match_rooms().await?;
            let mut state = match_state().lock();
            state.room_cache = rooms
                .get("rooms")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            state.last_get_rooms_timestamp = now;
        }

        let rule = (player.match_times.unwrap_or(0).max(0) as usize)
            .min(LINKPLAY_MATCH_PTT_ABS.len() - 1)
            .min(LINKPLAY_MATCH_UNLOCK_MIN.len() - 1);
        let ptt_abs = LINKPLAY_MATCH_PTT_ABS[rule];
        let unlock_min = LINKPLAY_MATCH_UNLOCK_MIN[rule];

        // join an existing room
        let room_cache = { match_state().lock().room_cache.clone() };
        for room_info in room_cache {
            let mut fits = true;
            let mut num = 0i64;
            if let Some(players) = room_info.get("players").and_then(|v| v.as_array()) {
                for j in players {
                    let pid = j
                        .get("player_id")
                        .and_then(|v| v.as_i64())
                        .or_else(|| {
                            j.get("player_id")
                                .and_then(|v| v.as_str())
                                .and_then(|s| s.parse().ok())
                        })
                        .unwrap_or(0);
                    if pid != 0 {
                        num += 1;
                        let rating = j.get("rating_ptt").and_then(|v| v.as_i64()).unwrap_or(0);
                        if (player.rating_ptt() - rating).abs() >= ptt_abs {
                            fits = false;
                            break;
                        }
                    }
                }
            }
            let room_unlock = room_info
                .get("song_unlock")
                .and_then(|v| v.as_str())
                .and_then(|s| b64_decode(s).ok())
                .unwrap_or_default();
            let available = player.calc_available_chart_num(&room_unlock);
            let next_state_timestamp = room_info
                .get("next_state_timestamp")
                .and_then(|v| v.as_f64())
                .or_else(|| {
                    room_info
                        .get("next_state_timestamp")
                        .and_then(|v| v.as_i64())
                        .map(|v| v as f64)
                })
                .unwrap_or(0.0);
            let can_join = fits
                && available >= unlock_min as usize
                && ((now_f64() + 2.0) * 1_000_000.0 < next_state_timestamp
                    || next_state_timestamp <= 0.0
                    || num == 1);
            if can_join {
                let room_code = room_info
                    .get("room_code")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let mut remote = RemoteMultiPlayer::default();
                remote.join_room(&room_code, &player).await?;
                {
                    let mut state = match_state().lock();
                    Self::clean_room_cache(&mut state);
                }
                Self::clear_player(user_id);
                return Ok(Some(remote.to_dict()));
            }
        }

        // pair up with another queued player: create a room
        let queue: Vec<Player> = match_state()
            .lock()
            .player_queue
            .values()
            .cloned()
            .collect();
        let timeout = LINKPLAY_MATCH_TIMEOUT_SECS as f64;
        for p in queue {
            if p.user_id == user_id || now_f64() - p.last_match_timestamp > timeout {
                continue;
            }
            let new_rule = (rule as i64).min(p.match_times.unwrap_or(0)).max(0) as usize;
            if (player.rating_ptt() - p.rating_ptt()).abs() < LINKPLAY_MATCH_PTT_ABS[new_rule]
                && player.calc_available_chart_num(&p.song_unlock)
                    >= LINKPLAY_MATCH_UNLOCK_MIN[new_rule] as usize
            {
                let mut remote = RemoteMultiPlayer::default();
                remote.create_room(&player).await?;
                Self::clear_player(user_id);
                {
                    let mut state = match_state().lock();
                    if let Some(other) = state.player_queue.get_mut(&p.user_id) {
                        other.match_room = Some(remote.room.clone());
                    }
                }
                return Ok(Some(remote.to_dict()));
            }
        }

        {
            let mut state = match_state().lock();
            if let Some(p) = state.player_queue.get_mut(&user_id) {
                p.match_times = Some(p.match_times.unwrap_or(0) + 1);
                p.last_match_timestamp = now_f64();
            }
        }
        Ok(None)
    }
}
