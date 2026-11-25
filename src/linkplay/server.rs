//! Link play server state + UDP/TCP handlers, ported from
//! linkplay_server/store.py, main.py (socketserver handlers) and the TCP router.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::OnceLock;

use parking_lot::Mutex;
use serde_json::{json, Value};

use crate::config::config;
use crate::util::{
    aes_gcm_128_decrypt, aes_gcm_128_encrypt, b64_decode, b64_encode, now_millis, rand_bytes,
};

use super::commands::handle_command;
use super::protocol::{b, bi, now_micros, CommandSender, Player, Room};

const TIME_LIMIT_MS: i64 = 3_600_000;
const TCP_MAX_LENGTH: u64 = 0x0fff_ffff;

#[derive(Debug, Clone)]
pub struct LinkPlayUser {
    pub key: Vec<u8>,
    pub room_id: u64,
    pub player_index: usize,
    pub player_id: u64,
}

#[derive(Default)]
pub struct Store {
    pub link_play_data: HashMap<u64, LinkPlayUser>,
    pub rooms: HashMap<u64, Room>,
    pub room_order: Vec<u64>,
    pub room_code_index: HashMap<String, u64>,
    pub share_token_index: HashMap<String, u64>,
    pub player_ids: HashSet<u64>,
}

static STORE: OnceLock<Mutex<Store>> = OnceLock::new();
static CLEAN_TIMER: AtomicI64 = AtomicI64::new(0);

pub fn store() -> &'static Mutex<Store> {
    STORE.get_or_init(|| Mutex::new(Store::default()))
}

fn random_room_code() -> String {
    let mut s = String::new();
    for _ in 0..4 {
        s.push(char::from(
            b'A' + (crate::util::rand_range(65, 90) - 65) as u8,
        ));
    }
    for _ in 0..2 {
        s.push(char::from(b'0' + (crate::util::rand_range(0, 9)) as u8));
    }
    s
}

fn random_share_token() -> String {
    const CHARSET: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    let mut s = String::new();
    for _ in 0..10 {
        let idx = crate::util::rand_range(0, 35) as usize;
        s.push(CHARSET[idx] as char);
    }
    s
}

fn unique_u64(existing: &HashSet<u64>, bytes: usize) -> u64 {
    loop {
        let raw = rand_bytes(bytes);
        let mut buf = [0u8; 8];
        for (i, b) in raw.iter().take(8).enumerate() {
            buf[i] = *b;
        }
        let x = u64::from_le_bytes(buf);
        if x != 0 && !existing.contains(&x) {
            return x;
        }
    }
}

fn unique_room_code(existing: &HashMap<String, u64>) -> String {
    loop {
        let code = random_room_code();
        if !existing.contains_key(&code) {
            return code;
        }
    }
}

fn unique_share_token(existing: &HashMap<String, u64>) -> String {
    loop {
        let t = random_share_token();
        if !existing.contains_key(&t) {
            return t;
        }
    }
}

pub fn clear_player(token: u64) {
    let mut store = store().lock();
    if let Some(user) = store.link_play_data.remove(&token) {
        let name = store
            .rooms
            .get(&user.room_id)
            .map(|r| {
                r.players
                    .get(user.player_index)
                    .map(|p| p.name())
                    .unwrap_or_default()
            })
            .unwrap_or_default();
        log::info!("Clean player `{name}`");
        store.player_ids.remove(&user.player_id);
    }
}

pub fn clear_room(room_id: u64) {
    let mut store = store().lock();
    if let Some(room) = store.rooms.remove(&room_id) {
        log::info!("Clean room `{}`", room.room_code);
        store.room_code_index.remove(&room.room_code);
        store.share_token_index.remove(&room.share_token);
        store.room_order.retain(|id| *id != room_id);
    }
}

fn memory_clean(store: &mut Store, now_us: i64) {
    let limit_us = TIME_LIMIT_MS * 1000;
    let mut clean_room_list: Vec<u64> = Vec::new();
    let mut clean_player_list: Vec<u64> = Vec::new();

    for (token, v) in store.link_play_data.iter() {
        let Some(room) = store.rooms.get(&v.room_id) else {
            continue;
        };
        if now_us - room.timestamp >= limit_us {
            clean_room_list.push(v.room_id);
        }
        if let Some(player) = room.players.get(v.player_index) {
            if now_us - player.last_timestamp >= limit_us {
                clean_player_list.push(*token);
            }
        }
    }
    for (room_id, room) in store.rooms.iter() {
        if now_us - room.timestamp >= limit_us {
            clean_room_list.push(*room_id);
        }
    }
    for room_id in clean_room_list {
        if let Some(room) = store.rooms.remove(&room_id) {
            store.room_code_index.remove(&room.room_code);
            store.share_token_index.remove(&room.share_token);
            store.room_order.retain(|id| *id != room_id);
        }
    }
    for token in clean_player_list {
        store.link_play_data.remove(&token);
    }
}

fn clean_check() {
    let now = now_millis();
    let last = CLEAN_TIMER.load(Ordering::SeqCst);
    if now - last >= TIME_LIMIT_MS {
        log::info!("Start cleaning memory...");
        CLEAN_TIMER.store(now, Ordering::SeqCst);
        let mut store = store().lock();
        memory_clean(&mut store, now * 1000);
    }
}

// ============================ TCP router ============================

fn generate_room(store: &mut Store) -> u64 {
    let existing: HashSet<u64> = store.rooms.keys().copied().collect();
    let room_id = unique_u64(&existing, 8);
    let mut room = Room {
        room_id,
        ..Default::default()
    };
    room.timestamp = now_micros();
    room.room_code = unique_room_code(&store.room_code_index);
    room.share_token = unique_share_token(&store.share_token_index);
    store
        .room_code_index
        .insert(room.room_code.clone(), room_id);
    store
        .share_token_index
        .insert(room.share_token.clone(), room_id);
    store.rooms.insert(room_id, room);
    store.room_order.push(room_id);
    room_id
}

fn generate_player(store: &mut Store, name: &str) -> u64 {
    let player_id = unique_u64(&store.player_ids, 3);
    store.player_ids.insert(player_id);
    let _ = name;
    player_id
}

fn endpoint_create_room(data: &Value) -> Value {
    let name = data
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let song_unlock = data
        .get("song_unlock")
        .and_then(|v| v.as_str())
        .and_then(|s| b64_decode(s).ok())
        .unwrap_or_default();
    let rating_ptt = data.get("rating_ptt").and_then(|v| v.as_i64()).unwrap_or(0) as u16;
    let is_hide_rating = data
        .get("is_hide_rating")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let match_times = data.get("match_times").filter(|v| !v.is_null()).cloned();

    let key = rand_bytes(16);
    let mut store = store().lock();

    let room_id = generate_room(&mut store);
    let player_id = generate_player(&mut store, &name);
    let room = store.rooms.get_mut(&room_id).expect("room");

    let mut player = Player::new(0);
    player.player_id = player_id;
    player.set_player_name(&name);
    if !song_unlock.is_empty() {
        player.song_unlock = song_unlock.clone();
    }
    player.rating_ptt = rating_ptt;
    player.is_hide_rating = if is_hide_rating { 1 } else { 0 };
    player.player_index = 0;
    player.token = room_id;

    room.song_unlock = if song_unlock.is_empty() {
        room.song_unlock.clone()
    } else {
        song_unlock.clone()
    };
    room.host_id = player_id;
    room.players[0] = player;

    if match_times.is_some() {
        room.is_public = 1;
        room.round_mode = 3;
        room.timed_mode = 1;
    }

    let token = room_id;
    let room_code = room.room_code.clone();
    store.link_play_data.insert(
        token,
        LinkPlayUser {
            key: key.clone(),
            room_id,
            player_index: 0,
            player_id,
        },
    );
    drop(store);

    log::info!("TCP-Create room `{room_code}` by player `{name}`");
    json!({
        "room_code": room_code,
        "room_id": room_id,
        "token": token,
        "key": b64_encode(&key),
        "player_id": player_id,
    })
}

fn endpoint_join_room(data: &Value) -> Value {
    let room_code = data
        .get("room_code")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_uppercase();
    let key = rand_bytes(16);
    let name = data
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let song_unlock = data
        .get("song_unlock")
        .and_then(|v| v.as_str())
        .and_then(|s| b64_decode(s).ok())
        .unwrap_or_default();
    let rating_ptt = data.get("rating_ptt").and_then(|v| v.as_i64()).unwrap_or(0) as u16;
    let is_hide_rating = data
        .get("is_hide_rating")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let match_times = data.get("match_times").filter(|v| !v.is_null()).cloned();

    let mut store = store().lock();
    let Some(&room_id) = store.room_code_index.get(&room_code) else {
        return json!(1202);
    };
    {
        let Some(room) = store.rooms.get_mut(&room_id) else {
            return json!(1202);
        };
        let player_num = room.player_num();
        if player_num == 4 {
            return json!(1201);
        }
        if player_num == 0 {
            return json!(1202);
        }
        if !matches!(room.state(), 0..=2) || (room.is_public != 0 && match_times.is_none()) {
            return json!(1205);
        }
    }

    let token = {
        let existing: HashSet<u64> = store.link_play_data.keys().copied().collect();
        unique_u64(&existing, 8)
    };
    let player_id = generate_player(&mut store, &name);
    let room = store.rooms.get_mut(&room_id).expect("room");

    let mut player = Player::new(0);
    player.token = token;
    player.player_id = player_id;
    player.set_player_name(&name);
    if !song_unlock.is_empty() {
        player.song_unlock = song_unlock.clone();
    }
    player.rating_ptt = rating_ptt;
    player.is_hide_rating = if is_hide_rating { 1 } else { 0 };

    room.update_song_unlock();
    let mut index = 0usize;
    for i in 0..4 {
        if room.players[i].player_id == 0 {
            player.player_index = i as u8;
            index = i;
            room.players[i] = player;
            break;
        }
    }
    let song_unlock_room = room.song_unlock.clone();
    let room_code_actual = room.room_code.clone();
    let room_id_out = room.room_id;
    store.link_play_data.insert(
        token,
        LinkPlayUser {
            key: key.clone(),
            room_id,
            player_index: index,
            player_id,
        },
    );
    drop(store);

    log::info!("TCP-Player `{name}` joins room `{room_code}`");
    json!({
        "room_code": room_code_actual,
        "room_id": room_id_out,
        "token": token,
        "key": b64_encode(&key),
        "player_id": player_id,
        "song_unlock": b64_encode(&song_unlock_room),
    })
}

fn parse_token(data: &Value) -> Option<u64> {
    data.get("token").and_then(|v| match v {
        Value::Number(n) => n.as_u64(),
        Value::String(s) => s.parse().ok(),
        _ => None,
    })
}

fn endpoint_update_room(data: &Value) -> Value {
    let Some(token) = parse_token(data) else {
        return json!(108);
    };
    let rating_ptt = data.get("rating_ptt").and_then(|v| v.as_i64()).unwrap_or(0) as u16;
    let is_hide_rating = data
        .get("is_hide_rating")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    let mut store = store().lock();
    let Some(user) = store.link_play_data.get(&token).cloned() else {
        return json!(108);
    };
    let Some(room) = store.rooms.get_mut(&user.room_id) else {
        return json!(108);
    };
    let player_index = user.player_index;
    if let Some(p) = room.players.get_mut(player_index) {
        p.rating_ptt = rating_ptt;
        p.is_hide_rating = if is_hide_rating { 1 } else { 0 };
    }
    let sender = CommandSender::new(room);
    let c12 = sender.command_12(room, player_index);
    room.command_queue.push(c12);

    log::info!("TCP-Room `{}` info update", room.room_code);
    let resp = json!({
        "room_code": room.room_code,
        "room_id": room.room_id,
        "key": b64_encode(&user.key),
        "player_id": user.player_id,
        "song_unlock": b64_encode(&room.song_unlock),
    });
    resp
}

fn endpoint_get_rooms(data: &Value) -> Value {
    let mut offset = data.get("offset").and_then(|v| v.as_i64()).unwrap_or(0);
    if offset < 0 {
        offset = 0;
    }
    let mut limit = data
        .get("limit")
        .and_then(|v| v.as_i64())
        .unwrap_or(100)
        .min(100);
    if limit < 0 {
        limit = 100;
    }

    let mut store = store().lock();
    let mut n = 0i64;
    let mut m = 0i64;
    let mut rooms: Vec<Value> = Vec::new();
    let mut f = false;
    let mut f2 = false;
    for room_id in store.room_order.clone() {
        let Some(room) = store.rooms.get_mut(&room_id) else {
            continue;
        };
        if room.player_num() == 0 {
            continue;
        }
        if m < offset {
            m += 1;
            continue;
        }
        if f {
            f2 = true;
            break;
        }
        n += 1;
        rooms.push(room.to_dict());
        if n >= limit {
            f = true;
        }
    }
    json!({
        "amount": n,
        "offset": offset,
        "limit": limit,
        "has_more": f2,
        "rooms": rooms,
    })
}

fn endpoint_select_room(data: &Value) -> Value {
    let room_code = data
        .get("room_code")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let share_token = data
        .get("share_token")
        .and_then(|v| v.as_str())
        .map(str::to_string);

    let mut store = store().lock();
    let room_id = if let Some(code) = room_code {
        store.room_code_index.get(&code).copied()
    } else if let Some(token) = share_token {
        store.share_token_index.get(&token).copied()
    } else {
        None
    };
    let Some(room_id) = room_id else {
        return json!(108);
    };
    let Some(room) = store.rooms.get_mut(&room_id) else {
        return json!(108);
    };
    let player_num = room.player_num();
    let is_playing = [4u8, 5, 6, 7].contains(&room.state());
    json!({
        "room_id": room.room_id,
        "room_code": room.room_code,
        "share_token": room.share_token,
        "is_enterable": player_num > 0 && player_num < 4 && room.state() == 2,
        "is_matchable": room.is_public != 0 && player_num > 0 && player_num < 4 && room.state() == 1,
        "is_playing": is_playing,
        "is_public": room.is_public == 1,
        "timed_mode": room.timed_mode == 1,
    })
}

fn endpoint_get_match_rooms() -> Value {
    let mut store = store().lock();
    let mut n = 0;
    let mut rooms: Vec<Value> = Vec::new();
    for room_id in store.room_order.clone() {
        let Some(room) = store.rooms.get_mut(&room_id) else {
            continue;
        };
        let player_num = room.player_num();
        let is_matchable =
            room.is_public != 0 && player_num > 0 && player_num < 4 && room.state() == 1;
        if !is_matchable {
            continue;
        }
        rooms.push(json!({
            "room_id": room.room_id,
            "room_code": room.room_code,
            "share_token": room.share_token,
            "is_matchable": is_matchable,
            "next_state_timestamp": room.next_state_timestamp,
            "song_unlock": b64_encode(&room.song_unlock),
            "players": room.players.iter().map(|i| json!({
                "player_id": i.player_id,
                "name": i.name(),
                "rating_ptt": i.rating_ptt,
            })).collect::<Vec<_>>(),
        }));
        n += 1;
        if n >= 100 {
            break;
        }
    }
    json!({"amount": n, "rooms": rooms})
}

/// TCPRouter.handle
pub fn tcp_router(raw_data: &Value) -> Value {
    clean_check();
    let Some(endpoint) = raw_data.get("endpoint").and_then(|v| v.as_str()) else {
        return json!({"code": 999});
    };
    let data = raw_data.get("data").cloned().unwrap_or(Value::Null);
    let result = match endpoint {
        "debug" => json!({"hello_world": "ok"}),
        "create_room" => endpoint_create_room(&data),
        "join_room" => endpoint_join_room(&data),
        "update_room" => endpoint_update_room(&data),
        "get_rooms" => endpoint_get_rooms(&data),
        "select_room" => endpoint_select_room(&data),
        "get_match_rooms" => endpoint_get_match_rooms(),
        _ => return json!({"code": 999}),
    };
    if result.is_number() {
        json!({"code": result})
    } else {
        json!({"code": 0, "data": result})
    }
}

// ============================ UDP / TCP servers ============================

fn tcp_aes_key() -> Vec<u8> {
    let mut key = config().linkplay_tcp_secret_key.as_bytes().to_vec();
    key.resize(16, 0);
    key.truncate(16);
    key
}

async fn udp_loop(socket: tokio::net::UdpSocket) {
    let mut buf = vec![0u8; 65536];
    loop {
        let (len, peer) = match socket.recv_from(&mut buf).await {
            Ok(v) => v,
            Err(e) => {
                log::error!("UDP recv error: {e}");
                continue;
            }
        };
        let msg = &buf[..len];
        if msg.len() < 36 {
            continue;
        }
        let token = bi(&msg[0..8]);
        let iv = &msg[8..20];
        let tag = &msg[20..36];
        let ciphertext = &msg[36..];

        let user = match store().lock().link_play_data.get(&token).cloned() {
            Some(u) => u,
            None => continue,
        };
        let key = user.key.clone();
        let plaintext = match aes_gcm_128_decrypt(&key, b"", iv, ciphertext, tag) {
            Ok(p) => p,
            Err(e) => {
                log::error!("UDP decrypt error: {e}");
                continue;
            }
        };

        let commands = {
            let mut store = store().lock();
            let Some(room) = store.rooms.get_mut(&user.room_id) else {
                continue;
            };
            let mut commands = handle_command(room, user.player_index, &plaintext);

            if room.players[user.player_index].player_id == 0 {
                let player_num = room.player_num();
                let room_id = room.room_id;
                drop(store);
                clear_player(token);
                if player_num == 0 {
                    clear_room(room_id);
                }
                commands.retain(|c| c.len() > 2 && c[2] == 0x12);
                commands
            } else {
                commands
            }
        };

        for command in commands {
            let encrypted = aes_gcm_128_encrypt(&key, &command, b"");
            let mut out = Vec::new();
            out.extend_from_slice(&b(token, 8));
            out.extend_from_slice(&encrypted.iv);
            out.extend_from_slice(&encrypted.tag);
            out.extend_from_slice(&encrypted.ciphertext);
            if let Err(e) = socket.send_to(&out, peer).await {
                log::error!("UDP send error: {e}");
            }
        }
    }
}

async fn tcp_loop(listener: tokio::net::TcpListener) {
    loop {
        let (stream, _peer) = match listener.accept().await {
            Ok(v) => v,
            Err(e) => {
                log::error!("TCP accept error: {e}");
                continue;
            }
        };
        tokio::spawn(tcp_connection(stream));
    }
}

async fn tcp_connection(mut stream: tokio::net::TcpStream) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let auth = config().linkplay_authentication.clone();
    let mut auth_buf = vec![0u8; auth.len()];
    if stream.read_exact(&mut auth_buf).await.is_err() {
        return;
    }
    if String::from_utf8_lossy(&auth_buf) != auth {
        let _ = stream.write_all(b"No authentication").await;
        log::warn!("TCP-No authentication");
        return;
    }

    let mut len_buf = [0u8; 8];
    if stream.read_exact(&mut len_buf).await.is_err() {
        return;
    }
    let cipher_len = u64::from_le_bytes(len_buf);
    if cipher_len > TCP_MAX_LENGTH {
        let _ = stream.write_all(b"Body too long").await;
        log::warn!("TCP-Body too long");
        return;
    }
    let mut iv = [0u8; 12];
    if stream.read_exact(&mut iv).await.is_err() {
        return;
    }
    let mut tag = [0u8; 16];
    if stream.read_exact(&mut tag).await.is_err() {
        return;
    }
    let mut ciphertext = vec![0u8; cipher_len as usize];
    if stream.read_exact(&mut ciphertext).await.is_err() {
        return;
    }

    let plaintext = match aes_gcm_128_decrypt(&tcp_aes_key(), b"", &iv, &ciphertext, &tag) {
        Ok(p) => p,
        Err(e) => {
            log::error!("TCP decrypt error: {e}");
            return;
        }
    };
    let data: Value = match serde_json::from_slice(&plaintext) {
        Ok(v) => v,
        Err(e) => {
            log::error!("TCP json error: {e}");
            return;
        }
    };

    let result = tcp_router(&data);
    let body = result.to_string();
    let encrypted = aes_gcm_128_encrypt(&tcp_aes_key(), body.as_bytes(), b"");
    let mut out = Vec::new();
    out.extend_from_slice(&(encrypted.ciphertext.len() as u64).to_le_bytes());
    out.extend_from_slice(&encrypted.iv);
    out.extend_from_slice(&encrypted.tag);
    out.extend_from_slice(&encrypted.ciphertext);
    let _ = stream.write_all(&out).await;
}

pub async fn spawn_server() -> Result<(), String> {
    let cfg = config();
    let host = cfg.linkplay_host.clone();
    let udp_port = cfg.linkplay_udp_port;
    let tcp_port = cfg.linkplay_tcp_port;

    let udp_addr = format!("{host}:{udp_port}");
    let udp = tokio::net::UdpSocket::bind(&udp_addr)
        .await
        .map_err(|e| format!("cannot bind link play UDP {udp_addr}: {e}"))?;
    tokio::spawn(udp_loop(udp));
    log::info!("Link Play UDP server is running on {udp_addr} ...");

    let tcp_addr = format!("{host}:{tcp_port}");
    let tcp = tokio::net::TcpListener::bind(&tcp_addr)
        .await
        .map_err(|e| format!("cannot bind link play TCP {tcp_addr}: {e}"))?;
    tokio::spawn(tcp_loop(tcp));
    log::info!("Link Play TCP server is running on {tcp_addr} ...");
    Ok(())
}
