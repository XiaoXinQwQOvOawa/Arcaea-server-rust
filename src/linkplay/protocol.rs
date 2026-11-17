//! Link play wire protocol, ported from linkplay_server/udp_class.py and
//! udp_sender.py: exact little-endian byte layouts of players/rooms/commands.

use serde_json::{json, Value};

use crate::config::config;
use crate::util::now_millis;

pub const PLAYER_PRE_TIMEOUT: i64 = 3_000_000; // microseconds
pub const PLAYER_TIMEOUT: i64 = 15_000_000;
pub const COMMAND_INTERVAL: i64 = 1_000_000;

pub fn now_micros() -> i64 {
    now_millis() * 1000
}

/// b(value, length): little-endian integer bytes.
pub fn b(value: u64, length: usize) -> Vec<u8> {
    let bytes = value.to_le_bytes();
    let mut out = Vec::with_capacity(length);
    for i in 0..length {
        out.push(if i < 8 { bytes[i] } else { 0 });
    }
    out
}

/// bi(bytes): little-endian integer.
pub fn bi(bytes: &[u8]) -> u64 {
    let mut buf = [0u8; 8];
    for (i, b) in bytes.iter().take(8).enumerate() {
        buf[i] = *b;
    }
    u64::from_le_bytes(buf)
}

#[derive(Debug, Clone)]
pub struct Score {
    pub difficulty: u8,
    pub score: u32,
    pub cleartype: u8,
    pub timer: u32,
    pub best_score_flag: u8,
    pub best_player_flag: u8,
    pub shiny_perfect_count: u16,
    pub perfect_count: u16,
    pub near_count: u16,
    pub miss_count: u16,
    pub early_count: u16,
    pub late_count: u16,
    pub healthy: u32,
}

impl Default for Score {
    fn default() -> Self {
        Self {
            difficulty: 0xff,
            score: 0,
            cleartype: 0,
            timer: 0,
            best_score_flag: 0,
            best_player_flag: 0,
            shiny_perfect_count: 0,
            perfect_count: 0,
            near_count: 0,
            miss_count: 0,
            early_count: 0,
            late_count: 0,
            healthy: 0,
        }
    }
}

impl Score {
    pub fn copy_from(&mut self, other: &Score) {
        *self = other.clone();
    }

    pub fn clear(&mut self) {
        *self = Score::default();
    }

    pub fn to_dict(&self) -> Value {
        json!({
            "difficulty": self.difficulty,
            "score": self.score,
            "cleartype": self.cleartype,
        })
    }
}

#[derive(Debug, Clone)]
pub struct Player {
    pub player_id: u64,
    pub player_name: [u8; 16],
    pub token: u64,

    pub character_id: u8,
    pub is_uncapped: u8,

    pub score: Score,
    pub last_score: Score,

    pub finish_flag: u8,
    pub player_state: u8,
    pub download_percent: u8,
    pub online: u8,

    pub last_timestamp: i64,
    pub extra_command_queue: Vec<Vec<u8>>,

    pub song_unlock: Vec<u8>,

    pub start_command_num: usize,

    pub voting: u16,
    pub player_index: u8,
    pub switch_2: u8,

    pub rating_ptt: u16,
    pub is_hide_rating: u8,
    pub is_staff: u8,
}

impl Player {
    pub fn new(player_index: u8) -> Self {
        let mut name = [0u8; 16];
        let default_name = b"EmptyPlayer";
        name[..default_name.len()].copy_from_slice(default_name);
        Self {
            player_id: 0,
            player_name: name,
            token: 0,
            character_id: 0xff,
            is_uncapped: 0,
            score: Score::default(),
            last_score: Score::default(),
            finish_flag: 0,
            player_state: 1,
            download_percent: 0,
            online: 0,
            last_timestamp: 0,
            extra_command_queue: Vec::new(),
            song_unlock: vec![0u8; crate::constant::LINKPLAY_UNLOCK_LENGTH],
            start_command_num: 0,
            voting: 0x8000,
            player_index,
            switch_2: 0,
            rating_ptt: 0,
            is_hide_rating: 0,
            is_staff: 0,
        }
    }

    pub fn name(&self) -> String {
        let end = self.player_name.iter().position(|&b| b == 0).unwrap_or(16);
        String::from_utf8_lossy(&self.player_name[..end]).to_string()
    }

    pub fn set_player_name(&mut self, player_name: &str) {
        let bytes = player_name.as_bytes();
        let len = bytes.len().min(16);
        self.player_name = [0u8; 16];
        self.player_name[..len].copy_from_slice(&bytes[..len]);
    }

    pub fn to_dict(&self) -> Value {
        json!({
            "multiplay_player_id": self.player_id,
            "name": self.name(),
            "is_online": self.online == 1,
            "character_id": self.character_id,
            "is_uncapped": self.is_uncapped == 1,
            "rating_ptt": self.rating_ptt,
            "is_hide_rating": self.is_hide_rating == 1,
            "last_song": {
                "difficulty": self.last_score.difficulty,
                "score": self.last_score.score,
                "cleartype": self.last_score.cleartype,
                "shine_perfect": self.last_score.shiny_perfect_count,
                "perfect": self.last_score.perfect_count,
                "near": self.last_score.near_count,
                "miss": self.last_score.miss_count,
                "early": self.last_score.early_count,
                "late": self.last_score.late_count,
            },
            "song": {
                "difficulty": self.score.difficulty,
                "score": self.score.score,
                "cleartype": self.score.cleartype,
            },
            "player_state": self.player_state,
            "last_timestamp": self.last_timestamp,
        })
    }

    pub fn info(&self) -> Vec<u8> {
        let mut re = Vec::new();
        re.extend(b(self.player_id, 8));
        re.push(self.character_id);
        re.push(self.is_uncapped);
        re.push(self.score.difficulty);
        re.extend(b(self.score.score as u64, 4));
        re.extend(b(self.score.timer as u64, 4));
        re.push(self.score.cleartype);
        re.push(self.player_state);
        re.push(self.download_percent);
        re.push(self.online);
        re.extend(b(self.voting as u64, 2));
        re.push(self.player_index);
        re.push(self.switch_2);
        re.extend(b(self.rating_ptt as u64, 2));
        re.push(self.is_hide_rating);
        re.push(self.is_staff);
        re
    }

    pub fn last_score_info(&self) -> Vec<u8> {
        if self.player_id == 0 {
            let mut re = vec![0xffu8, 0xff];
            re.extend(vec![0u8; 23]);
            return re;
        }
        let x = &self.last_score;
        let mut re = Vec::new();
        re.push(self.character_id);
        re.push(x.difficulty);
        re.extend(b(x.score as u64, 4));
        re.push(x.cleartype);
        re.push(x.best_score_flag);
        re.push(x.best_player_flag);
        re.extend(b(x.shiny_perfect_count as u64, 2));
        re.extend(b(x.perfect_count as u64, 2));
        re.extend(b(x.near_count as u64, 2));
        re.extend(b(x.miss_count as u64, 2));
        re.extend(b(x.early_count as u64, 2));
        re.extend(b(x.late_count as u64, 2));
        re.extend(b(x.healthy as u64, 4));
        re
    }
}

#[derive(Debug, Clone)]
pub struct Room {
    pub room_id: u64,
    pub room_code: String,
    pub share_token: String,

    pub countdown: u32,
    pub timestamp: i64,
    pub _state: u8,
    pub song_idx: u16,
    pub last_song_idx: u16,

    pub song_unlock: Vec<u8>,

    pub host_id: u64,
    pub players: [Player; 4],

    pub interval: u16,
    pub times: u64,

    pub round_mode: u8,
    pub is_public: u8,
    pub timed_mode: u8,

    pub selected_voter_player_id: u64,

    pub command_queue: Vec<Vec<u8>>,

    pub next_state_timestamp: i64,
}

impl Default for Room {
    fn default() -> Self {
        Self {
            room_id: 0,
            room_code: "AAAA00".into(),
            share_token: "abcde12345".into(),
            countdown: 0xffffffff,
            timestamp: 0,
            _state: 0,
            song_idx: 0xffff,
            last_song_idx: 0xffff,
            song_unlock: vec![0xffu8; crate::constant::LINKPLAY_UNLOCK_LENGTH],
            host_id: 0,
            players: [
                Player::new(0),
                Player::new(1),
                Player::new(2),
                Player::new(3),
            ],
            interval: 1000,
            times: 100,
            round_mode: 1,
            is_public: 0,
            timed_mode: 0,
            selected_voter_player_id: 0,
            command_queue: Vec::new(),
            next_state_timestamp: 0,
        }
    }
}

impl Room {
    pub fn state(&self) -> u8 {
        self._state
    }

    pub fn set_state(&mut self, value: u8) {
        self._state = value;
        self.countdown = 0xffffffff;
    }

    pub fn command_queue_length(&self) -> usize {
        self.command_queue.len()
    }

    pub fn player_num(&mut self) -> usize {
        let now = now_micros();
        if now - self.timestamp >= 1_000_000 {
            let _ = self.check_player_online(now);
        }
        self.players.iter().filter(|p| p.player_id != 0).count()
    }

    /// check_player_online -> (changed, kicked player indexes)
    pub fn check_player_online(&mut self, now: i64) -> (bool, Vec<usize>) {
        let mut flag = false;
        let mut indexes = Vec::new();
        for i in 0..4 {
            let p = &self.players[i];
            if p.player_id == 0 || p.last_timestamp == 0 {
                continue;
            }
            if now - p.last_timestamp >= PLAYER_TIMEOUT {
                self.delete_player(i);
                flag = true;
                indexes.push(i);
            } else if p.online == 1 && now - p.last_timestamp >= PLAYER_PRE_TIMEOUT {
                self.players[i].online = 0;
                indexes.push(i);
            }
        }
        (flag, indexes)
    }

    pub fn get_players_info(&self) -> Vec<u8> {
        let mut re = Vec::new();
        for p in &self.players {
            re.extend(p.info());
            re.push(0);
            re.extend_from_slice(&p.player_name);
        }
        re
    }

    pub fn get_player_last_score(&self) -> Vec<u8> {
        if self.last_song_idx == 0xffff {
            let mut pattern = vec![0xffu8, 0xff];
            pattern.extend(vec![0u8; 23]);
            let mut out = Vec::new();
            for _ in 0..4 {
                out.extend_from_slice(&pattern);
            }
            return out;
        }
        let mut out = Vec::new();
        for p in &self.players {
            out.extend(p.last_score_info());
        }
        out
    }

    pub fn make_round(&mut self) {
        for i in 0..4 {
            if self.players[i].player_id == self.host_id {
                for j in 1..4 {
                    let player = &self.players[(i + j) % 4];
                    if player.player_id != 0 {
                        self.host_id = player.player_id;
                        log::info!(
                            "Player `{}` becomes the host of room `{}`",
                            player.name(),
                            self.room_code
                        );
                        break;
                    }
                }
                break;
            }
        }
    }

    pub fn delete_player(&mut self, player_index: usize) {
        if player_index >= 4 {
            return;
        }
        let player = self.players[player_index].clone();
        if player.player_id == self.host_id {
            self.make_round();
        }
        log::info!(
            "Player `{}` leaves room `{}`",
            player.name(),
            self.room_code
        );
        self.players[player_index].online = 0;
        self.players[player_index] = Player::new(player_index as u8);
        self.update_song_unlock();

        if self._state == 2 || self._state == 3 {
            self.set_state(1);
            self.song_idx = 0xffff;
            self.voting_clear();
        }
        if (self._state == 1 || self._state == 2) && self.timed_mode != 0 && self.player_num() <= 1
        {
            self.next_state_timestamp = 0;
            self.countdown = 0xffffffff;
        }
    }

    pub fn update_song_unlock(&mut self) {
        // Python uses one giant integer AND; operate per byte to keep it exact.
        let mut bytes = vec![0xffu8; crate::constant::LINKPLAY_UNLOCK_LENGTH];
        for p in &self.players {
            if p.player_id != 0 {
                for (i, b) in p.song_unlock.iter().enumerate().take(bytes.len()) {
                    bytes[i] &= b;
                }
            }
        }
        self.song_unlock = bytes;
    }

    pub fn is_ready(&mut self, old_state: u8, player_state: u8) -> bool {
        if self._state == old_state {
            for p in &self.players {
                if p.player_id != 0 && (p.player_state != player_state || p.online == 0) {
                    return false;
                }
            }
            return true;
        }
        false
    }

    pub fn is_finish(&self) -> bool {
        if self._state != 7 {
            return false;
        }
        for p in &self.players {
            if p.player_id != 0 && (p.finish_flag == 0 || p.online == 0) {
                return false;
            }
        }
        true
    }

    pub fn make_finish(&mut self) {
        self.set_state(8);
        self.last_song_idx = self.song_idx;
        let mut max_score = 0u32;
        let mut max_score_i: Vec<usize> = Vec::new();
        for i in 0..4 {
            let p = &mut self.players[i];
            if p.player_id == 0 {
                continue;
            }
            p.finish_flag = 0;
            p.last_score.copy_from(&p.score);
            p.last_score.best_player_flag = 0;
            if p.last_score.score > max_score {
                max_score = p.last_score.score;
                max_score_i = vec![i];
            } else if p.last_score.score == max_score {
                max_score_i.push(i);
            }
        }
        for i in max_score_i {
            self.players[i].last_score.best_player_flag = 1;
        }
        self.voting_clear();
        for p in &mut self.players {
            p.score.clear();
        }
        log::info!(
            "Room `{}` finishes song `{}`",
            self.room_code,
            self.song_idx
        );
        for p in &self.players {
            if p.player_id != 0 {
                log::info!(
                    "- Player `{}` - score {}, cleartype {}",
                    p.name(),
                    p.last_score.score,
                    p.last_score.cleartype
                );
            }
        }
    }

    pub fn is_all_player_voted(&self) -> bool {
        if self._state != 2 {
            return false;
        }
        for p in &self.players {
            if p.player_id != 0 && p.voting == 0x8000 {
                return false;
            }
        }
        true
    }

    pub fn random_song(&mut self) {
        let mut random_list = Vec::new();
        for i in 0..crate::constant::LINKPLAY_UNLOCK_LENGTH {
            for j in 0..8 {
                if i < self.song_unlock.len() && self.song_unlock[i] & (1 << j) != 0 {
                    random_list.push(i * 8 + j);
                }
            }
        }
        if random_list.is_empty() {
            self.song_idx = 0;
        } else {
            let idx = crate::util::rand_range(0, random_list.len() as i64 - 1) as usize;
            self.song_idx = random_list[idx] as u16;
        }
    }

    pub fn make_voting(&mut self) {
        self.set_state(3);
        self.selected_voter_player_id = 0;
        let mut random_list = Vec::new();
        let mut random_list_player_id = Vec::new();
        for p in &self.players {
            if p.player_id == 0 || p.voting == 0xffff || p.voting == 0x8000 {
                continue;
            }
            random_list.push(p.voting);
            random_list_player_id.push(p.player_id);
        }
        if !random_list.is_empty() {
            let idx = crate::util::rand_range(0, random_list.len() as i64 - 1) as usize;
            self.song_idx = random_list[idx].wrapping_mul(5);
            self.selected_voter_player_id = random_list_player_id[idx];
        } else {
            self.random_song();
        }
        log::info!("Room `{}` votes song `{}`", self.room_code, self.song_idx);
    }

    pub fn voting_clear(&mut self) {
        self.selected_voter_player_id = 0;
        for p in &mut self.players {
            p.voting = 0x8000;
        }
    }

    pub fn should_next_state(&mut self) -> bool {
        if self.timed_mode == 0 && ![4, 5, 6].contains(&self._state) {
            self.countdown = 0xffffffff;
            return false;
        }
        let now = now_micros();
        if self.countdown == 0xffffffff {
            let countdown = match self._state {
                1 if self.is_public != 0 => Some(15 * 1_000_000i64),
                2 => Some(45 * 1_000_000),
                3 => Some(45 * 1_000_000),
                4 => Some(4 * 1_000_000),
                5 | 6 => Some(6 * 1_000_000),
                8 => Some(60 * 1_000_000),
                _ => None,
            };
            match countdown {
                Some(c) => self.next_state_timestamp = now + c,
                None => return false,
            }
        }
        self.countdown = ((self.next_state_timestamp - now) / 1000).max(0) as u32;
        if self.countdown == 0 {
            self.countdown = 0;
            return true;
        }
        false
    }

    pub fn to_dict(&mut self) -> Value {
        let player_num = self.player_num();
        let players: Vec<Value> = self
            .players
            .iter()
            .filter(|p| p.player_id != 0)
            .map(|p| {
                let mut d = p.to_dict();
                d["is_host"] = json!(p.player_id == self.host_id);
                d
            })
            .collect();
        let is_playing = [4, 5, 6, 7].contains(&self._state);
        json!({
            "room_id": self.room_id,
            "room_code": self.room_code,
            "share_token": self.share_token,
            "state": self._state,
            "song_idx": self.song_idx,
            "last_song_idx": if is_playing { 0xffff } else { self.last_song_idx },
            "host_id": self.host_id,
            "players": players,
            "round_mode": self.round_mode,
            "last_timestamp": self.timestamp,
            "is_enterable": player_num > 0 && player_num < 4 && self._state == 2,
            "is_matchable": self.is_public != 0 && player_num > 0 && player_num < 4 && self._state == 1,
            "is_playing": is_playing,
            "is_public": self.is_public == 1,
            "timed_mode": self.timed_mode == 1,
        })
    }

    pub fn room_info(&self) -> Vec<u8> {
        let mut re = Vec::new();
        re.extend(b(self.host_id, 8));
        re.push(self._state);
        re.extend(b(self.countdown as u64, 4));
        re.extend(b(self.timestamp as u64, 8));
        re.extend(b(self.song_idx as u64, 2));
        re.extend(b(self.interval as u64, 2));
        re.extend(b(self.times, 7));
        re.extend(self.get_player_last_score());
        re.extend(b(self.last_song_idx as u64, 2));
        re.push(self.round_mode);
        re.push(self.is_public);
        re.push(self.timed_mode);
        re.extend(b(self.selected_voter_player_id, 8));
        re
    }
}

// ============================ CommandSender ============================

const PADDING: [&[u8]; 17] = [
    b"",
    b"\x00",
    b"\x00\x00",
    b"\x00\x00\x00",
    b"\x00\x00\x00\x00",
    b"\x00\x00\x00\x00\x00",
    b"\x00\x00\x00\x00\x00\x00",
    b"\x00\x00\x00\x00\x00\x00\x00",
    b"\x00\x00\x00\x00\x00\x00\x00\x00",
    b"\x00\x00\x00\x00\x00\x00\x00\x00\x00",
    b"\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00",
    b"\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00",
    b"\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00",
    b"\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00",
    b"\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00",
    b"\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00",
    b"",
];

pub const PROTOCOL_NAME: &[u8] = b"\x06\x16";
pub const PROTOCOL_VERSION: u8 = 0x0e;

pub struct CommandSender {
    pub timestamp: i64,
    pub random_code: Option<Vec<u8>>,
}

impl CommandSender {
    /// Constructor updates room.timestamp (Python side effect).
    pub fn new(room: &mut Room) -> Self {
        let timestamp = now_micros();
        room.timestamp = timestamp + 1;
        Self {
            timestamp,
            random_code: None,
        }
    }

    fn random_code_bytes(&self) -> Vec<u8> {
        // Python: urandom(4) + b'\0\0\0\0'; stored once per parser
        self.random_code.clone().unwrap_or_else(|| {
            let mut v = crate::util::rand_bytes(4);
            v.extend_from_slice(&[0u8; 4]);
            v
        })
    }

    pub fn command_encode(parts: &[&[u8]]) -> Vec<u8> {
        let mut r = Vec::new();
        for p in parts {
            r.extend_from_slice(p);
        }
        let pad = 16 - (r.len() % 16);
        r.extend_from_slice(PADDING[pad]);
        r
    }

    fn command_prefix(&self, room: &Room, command: u8) -> Vec<u8> {
        let mut length = room.command_queue_length() as u64;
        if (0x10..=0x1f).contains(&command) {
            length += 1;
        }
        let mut out = Vec::new();
        out.extend_from_slice(PROTOCOL_NAME);
        out.push(command);
        out.push(PROTOCOL_VERSION);
        out.extend(b(room.room_id, 8));
        out.extend(b(length, 4));
        out
    }

    pub fn command_0c(&self, room: &Room) -> Vec<u8> {
        Self::command_encode(&[
            &self.command_prefix(room, 0x0c),
            &self.random_code_bytes(),
            &[room.state()],
            &b(room.countdown as u64, 4),
            &b(self.timestamp as u64, 8),
        ])
    }

    pub fn command_0d(&self, room: &Room, code: u8) -> Vec<u8> {
        Self::command_encode(&[
            &self.command_prefix(room, 0x0d),
            &self.random_code_bytes(),
            &[code],
        ])
    }

    pub fn command_0e(&self, room: &Room, player_index: usize) -> Vec<u8> {
        let p = &room.players[player_index];
        Self::command_encode(&[
            &self.command_prefix(room, 0x0e),
            &p.info(),
            &b(p.last_score.score as u64, 4),
            &[0u8; 4],
            &b(p.last_score.timer as u64, 4),
            &[0u8; 4],
        ])
    }

    pub fn command_0f(&self, room: &Room, player_index: usize, song_idx: u16) -> Vec<u8> {
        let p = &room.players[player_index];
        Self::command_encode(&[
            &self.command_prefix(room, 0x0f),
            &b(p.player_id, 8),
            &b(song_idx as u64, 2),
        ])
    }

    pub fn command_10(&self, room: &Room) -> Vec<u8> {
        Self::command_encode(&[
            &self.command_prefix(room, 0x10),
            &self.random_code_bytes(),
            &b(room.host_id, 8),
        ])
    }

    pub fn command_11(&self, room: &Room) -> Vec<u8> {
        Self::command_encode(&[
            &self.command_prefix(room, 0x11),
            &self.random_code_bytes(),
            &room.get_players_info(),
        ])
    }

    pub fn command_12(&self, room: &Room, player_index: usize) -> Vec<u8> {
        let p = &room.players[player_index];
        Self::command_encode(&[
            &self.command_prefix(room, 0x12),
            &self.random_code_bytes(),
            &[player_index as u8],
            &p.info(),
        ])
    }

    pub fn command_13(&self, room: &Room) -> Vec<u8> {
        Self::command_encode(&[
            &self.command_prefix(room, 0x13),
            &self.random_code_bytes(),
            &room.room_info(),
        ])
    }

    pub fn command_14(&self, room: &Room) -> Vec<u8> {
        Self::command_encode(&[
            &self.command_prefix(room, 0x14),
            &self.random_code_bytes(),
            &room.song_unlock,
        ])
    }

    pub fn command_15(&self, room: &Room) -> Vec<u8> {
        Self::command_encode(&[
            &self.command_prefix(room, 0x15),
            &room.get_players_info(),
            &room.song_unlock,
            &room.room_info(),
        ])
    }

    pub fn command_21(&self, room: &Room, player_index: usize, sticker_id: u16) -> Vec<u8> {
        let p = &room.players[player_index];
        Self::command_encode(&[
            &self.command_prefix(room, 0x21),
            &b(p.player_id, 8),
            &b(sticker_id as u64, 2),
        ])
    }
}

#[allow(dead_code)]
fn _touch() {
    let _ = config().linkplay_udp_port;
}
