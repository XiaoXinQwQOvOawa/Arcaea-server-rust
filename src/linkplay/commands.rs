//! Command parser for UDP game packets, ported from linkplay_server/udp_parser.py.

use super::protocol::{bi, CommandSender, Room, COMMAND_INTERVAL};

/// get_commands: dispatch by command[2], then flush queued commands.
pub fn handle_command(room: &mut Room, player_index: usize, command: &[u8]) -> Vec<Vec<u8>> {
    if command.len() < 16 {
        return Vec::new();
    }
    // Guard against short packets (Python would raise IndexError and drop the
    // packet; here a missing guard would panic the UDP task).
    let required_len = match command[2] {
        0x01 => 32,
        0x02 => 26,
        0x03 => 47,
        0x04 => 32,
        0x07 => 24,
        0x09 => 38,
        0x0b => 18,
        0x20 => 18,
        0x22 => 27,
        0x23 => 26,
        _ => 16,
    };
    if command.len() < required_len {
        return Vec::new();
    }
    let mut sender = CommandSender::new(room);
    let result = match command[2] {
        0x01 => command_01(room, &mut sender, command),
        0x02 => command_02(room, &mut sender, command, player_index),
        0x03 => command_03(room, &mut sender, command, player_index),
        0x04 => command_04(room, &mut sender, command, player_index),
        0x06 => command_06(room, &mut sender, command),
        0x07 => command_07(room, &mut sender, command, player_index),
        0x08 => {
            log::warn!("Command 08 is outdated");
            Vec::new()
        }
        0x09 => command_09(room, &mut sender, command, player_index),
        0x0a => command_0a(room, &mut sender, player_index),
        0x0b => command_0b(room, &mut sender, command, player_index),
        0x20 => command_20(room, &mut sender, command, player_index),
        0x22 => command_22(room, &mut sender, command),
        0x23 => command_23(room, &mut sender, command, player_index),
        _ => return Vec::new(),
    };

    let mut re: Vec<Vec<u8>> = Vec::new();
    let mut flag_13 = false;
    let client_index = bi(&command[12..16]);
    let start = client_index.max(room.players[player_index].start_command_num as u64) as usize;
    let mut i = start;
    while i < room.command_queue.len() {
        if room.command_queue[i].len() > 2 && room.command_queue[i][2] == 0x13 {
            if flag_13 {
                break;
            }
            flag_13 = true;
        }
        re.push(room.command_queue[i].clone());
        i += 1;
    }

    {
        let extra = &mut room.players[player_index].extra_command_queue;
        if !extra.is_empty() {
            let skip = extra.len().saturating_sub(12);
            re.extend(extra[skip..].iter().cloned());
            extra.clear();
        }
    }

    re.extend(result);
    re
}

fn set_random_code(sender: &mut CommandSender, command: &[u8]) {
    sender.random_code = Some(command.get(16..24).unwrap_or(&[]).to_vec());
}

fn command_01(room: &mut Room, sender: &mut CommandSender, command: &[u8]) -> Vec<Vec<u8>> {
    let player_id = bi(&command[24..32]);
    for p in &room.players {
        if p.player_id == player_id && p.online == 1 {
            room.host_id = player_id;
            log::info!(
                "Player `{}` becomes the host of room `{}`",
                p.name(),
                room.room_code
            );
        }
    }
    set_random_code(sender, command);
    let cmd = sender.command_10(room);
    room.command_queue.push(cmd);
    Vec::new()
}

fn command_02(
    room: &mut Room,
    sender: &mut CommandSender,
    command: &[u8],
    player_index: usize,
) -> Vec<Vec<u8>> {
    if room.round_mode == 3 {
        log::warn!("Error: round_mode == 3 in command 02");
        return Vec::new();
    }
    set_random_code(sender, command);
    let song_idx = bi(&command[24..26]) as u16;

    let mut flag = 5u8;
    if room.state() == 2 {
        flag = 0;
        room.set_state(3);
        room.song_idx = song_idx;
        log::info!(
            "Room `{}` song selected: idx {song_idx} (player index {player_index})",
            room.room_code
        );
        let c11 = sender.command_11(room);
        room.command_queue.push(c11);
        let c13 = sender.command_13(room);
        room.command_queue.push(c13);
    } else {
        log::info!(
            "Room `{}` song selection rejected in state {} (player index {player_index})",
            room.room_code,
            room.state()
        );
    }
    vec![sender.command_0d(room, flag)]
}

fn command_03(
    room: &mut Room,
    sender: &mut CommandSender,
    command: &[u8],
    player_index: usize,
) -> Vec<Vec<u8>> {
    set_random_code(sender, command);
    {
        let player = &mut room.players[player_index];
        player.score.score = bi(&command[24..28]) as u32;
        player.score.cleartype = command[28];
        player.score.difficulty = command[29];
        player.score.best_score_flag = command[30];
        player.score.shiny_perfect_count = bi(&command[31..33]) as u16;
        player.score.perfect_count = bi(&command[33..35]) as u16;
        player.score.near_count = bi(&command[35..37]) as u16;
        player.score.miss_count = bi(&command[37..39]) as u16;
        player.score.early_count = bi(&command[39..41]) as u16;
        player.score.late_count = bi(&command[41..43]) as u16;
        player.score.healthy = bi(&command[43..47]) as u32;
        player.finish_flag = 1;
        player.last_timestamp -= COMMAND_INTERVAL;
    }
    room.last_song_idx = room.song_idx;

    let c12 = sender.command_12(room, player_index);
    room.command_queue.push(c12);

    if room.is_finish() {
        room.make_finish();
        let c13 = sender.command_13(room);
        room.command_queue.push(c13);
    }
    Vec::new()
}

fn command_04(
    room: &mut Room,
    sender: &mut CommandSender,
    command: &[u8],
    player_index: usize,
) -> Vec<Vec<u8>> {
    set_random_code(sender, command);
    let player_id = bi(&command[24..32]);
    let mut flag = 2u8;
    if room.players[player_index].player_id == room.host_id && player_id != room.host_id {
        for i in 0..4 {
            if room.players[i].player_id == player_id {
                flag = 1;
                log::info!(
                    "Room `{}` player {player_id} kicked by player index {player_index}",
                    room.room_code
                );
                room.delete_player(i);
                let c12 = sender.command_12(room, i);
                room.command_queue.push(c12);
                let c14 = sender.command_14(room);
                room.command_queue.push(c14);
                break;
            }
        }
    }
    vec![sender.command_0d(room, flag)]
}

fn command_06(room: &mut Room, sender: &mut CommandSender, command: &[u8]) -> Vec<Vec<u8>> {
    set_random_code(sender, command);
    room.set_state(1);
    room.song_idx = 0xffff;
    room.voting_clear();
    let c13 = sender.command_13(room);
    room.command_queue.push(c13);
    Vec::new()
}

fn command_07(
    room: &mut Room,
    sender: &mut CommandSender,
    command: &[u8],
    player_index: usize,
) -> Vec<Vec<u8>> {
    set_random_code(sender, command);
    let len = crate::constant::LINKPLAY_UNLOCK_LENGTH;
    let end = (24 + len).min(command.len());
    if command.len() > 24 {
        room.players[player_index].song_unlock = command[24..end].to_vec();
        if room.players[player_index].song_unlock.len() < len {
            room.players[player_index].song_unlock.resize(len, 0);
        }
    }
    room.update_song_unlock();
    let c14 = sender.command_14(room);
    room.command_queue.push(c14);
    Vec::new()
}

fn command_09(
    room: &mut Room,
    sender: &mut CommandSender,
    command: &[u8],
    player_index: usize,
) -> Vec<Vec<u8>> {
    set_random_code(sender, command);

    if bi(&command[12..16]) == 0 {
        room.players[player_index].online = 1;
        room.set_state(1);
        room.update_song_unlock();
        room.players[player_index].start_command_num = room.command_queue_length();
        let c15 = sender.command_15(room);
        room.command_queue.push(c15);
        return Vec::new();
    }

    let mut flag_0c = false;
    if sender.timestamp - room.players[player_index].last_timestamp >= COMMAND_INTERVAL {
        flag_0c = true;
        room.players[player_index].last_timestamp = sender.timestamp;
    }

    // offline check (kicks append their own cmd12)
    let (_changed, player_index_list) = room.check_player_online(sender.timestamp);
    for i in &player_index_list {
        let c12 = sender.command_12(room, *i);
        room.command_queue.push(c12);
    }

    let mut flag_11 = false;
    let mut flag_12 = false;
    let mut flag_13 = false;

    if room.players[player_index].online == 0 {
        flag_12 = true;
        room.players[player_index].online = 1;
    }

    if room.timed_mode != 0
        && (room.state() == 1 || room.state() == 2)
        && room.players[player_index].player_state == 8
    {
        // still on the result screen -> kick
        room.delete_player(player_index);
        let c12 = sender.command_12(room, player_index);
        room.command_queue.push(c12);
        let c14 = sender.command_14(room);
        room.command_queue.push(c14);
    }

    let players_ready_1 = room.is_ready(1, 1);
    let player_num = room.player_num();
    if players_ready_1
        && ((player_num > 1 && room.is_public == 0) || (room.is_public != 0 && player_num == 4))
    {
        flag_13 = true;
        room.set_state(2);
    }

    if room.state() == 1 && room.is_public != 0 && player_num > 1 && room.should_next_state() {
        flag_0c = true;
        flag_13 = true;
        room.set_state(2);
    }

    if (room.state() == 2 || room.state() == 3) && player_num < 2 {
        flag_13 = true;
        room.set_state(1);
    }

    if room.state() == 2 && room.should_next_state() {
        flag_0c = true;
        room.set_state(3);
        flag_13 = true;
        if room.round_mode == 3 {
            room.make_voting();
        } else {
            room.random_song();
        }
    }

    let state_byte = command[32];
    let diff_byte = command[33];
    let clear_byte = command[34];
    let download_byte = command[35];
    let char_byte = command[36];
    let uncap_byte = command[37];

    if room.players[player_index].player_state != state_byte {
        flag_12 = true;
        room.players[player_index].player_state = state_byte;
    }

    let ps = room.players[player_index].player_state;
    if room.players[player_index].score.difficulty != diff_byte && ![5, 6, 7, 8].contains(&ps) {
        flag_12 = true;
        room.players[player_index].score.difficulty = diff_byte;
    }

    let ps = room.players[player_index].player_state;
    if room.players[player_index].score.cleartype != clear_byte && ps != 7 && ps != 8 {
        flag_12 = true;
        room.players[player_index].score.cleartype = clear_byte;
    }

    if room.players[player_index].download_percent != download_byte {
        flag_12 = true;
        room.players[player_index].download_percent = download_byte;
    }
    if room.players[player_index].character_id != char_byte {
        flag_12 = true;
        room.players[player_index].character_id = char_byte;
    }
    if room.players[player_index].is_uncapped != uncap_byte {
        flag_12 = true;
        room.players[player_index].is_uncapped = uncap_byte;
    }

    if room.state() == 3 {
        let score_now = bi(&command[24..28]) as u32;
        if room.players[player_index].score.score != score_now {
            flag_12 = true;
            room.players[player_index].score.score = score_now;
        }
    }

    let ready_3 = room.is_ready(3, 4);
    if ready_3 || (room.state() == 3 && room.should_next_state()) {
        flag_13 = true;
        flag_0c = true;
        room.set_state(4);
        if room.round_mode == 2 {
            room.make_round();
        }
        log::info!("Room `{}` starts playing", room.room_code);
        for p in &mut room.players {
            p.finish_flag = 0;
        }
    }

    if room.state() == 4 && room.should_next_state() {
        room.set_state(5);
        flag_11 = true;
        flag_13 = true;
    }

    if room.state() == 5 {
        flag_13 = true;
        if room.is_ready(5, 6) {
            room.set_state(6);
        }
        if room.is_ready(5, 7) {
            room.set_state(7);
        }
    }

    if (room.state() == 5 || room.state() == 6) && room.should_next_state() {
        room.set_state(7);
        flag_13 = true;
    }

    if room.state() == 7 || room.state() == 8 {
        let player_now_timer = bi(&command[28..32]) as u32;
        if room.players[player_index].score.timer < player_now_timer
            || (player_now_timer == 0 && room.players[player_index].score.timer != 0)
        {
            room.players[player_index].last_score.timer = room.players[player_index].score.timer;
            room.players[player_index].last_score.score = room.players[player_index].score.score;
            room.players[player_index].score.timer = player_now_timer;
            room.players[player_index].score.score = bi(&command[24..28]) as u32;
        }

        if room.players[player_index].score.timer != 0 || room.state() != 8 {
            let c = sender.command_0e(room, player_index);
            for p in &mut room.players {
                p.extra_command_queue.push(c.clone());
            }
        }

        if room.is_ready(8, 1) {
            flag_13 = true;
            room.set_state(1);
            room.song_idx = 0xffff;
        }

        if room.state() == 8 && room.should_next_state() {
            flag_0c = true;
            flag_13 = true;
            room.set_state(1);
            room.song_idx = 0xffff;
        }

        if room.timed_mode != 0
            && (room.state() == 1 || room.state() == 2)
            && room.players[player_index].player_state == 8
        {
            room.delete_player(player_index);
            let c12 = sender.command_12(room, player_index);
            room.command_queue.push(c12);
            let c14 = sender.command_14(room);
            room.command_queue.push(c14);
        }

        if room.is_finish() {
            room.make_finish();
            flag_13 = true;
        }
    }

    if flag_11 {
        let c11 = sender.command_11(room);
        room.command_queue.push(c11);
    }
    if flag_12 {
        let c12 = sender.command_12(room, player_index);
        room.command_queue.push(c12);
    }
    if flag_13 {
        let c13 = sender.command_13(room);
        room.command_queue.push(c13);
    }

    if flag_0c {
        vec![sender.command_0c(room)]
    } else {
        Vec::new()
    }
}

fn command_0a(room: &mut Room, sender: &mut CommandSender, player_index: usize) -> Vec<Vec<u8>> {
    room.delete_player(player_index);
    let c12 = sender.command_12(room, player_index);
    room.command_queue.push(c12);
    let c13 = sender.command_13(room);
    room.command_queue.push(c13);
    let c14 = sender.command_14(room);
    room.command_queue.push(c14);
    Vec::new()
}

fn command_0b(
    room: &mut Room,
    sender: &mut CommandSender,
    command: &[u8],
    player_index: usize,
) -> Vec<Vec<u8>> {
    let song_idx = bi(&command[16..18]) as u16;
    for i in 0..4 {
        if player_index != i && room.players[i].online == 1 {
            let c = sender.command_0f(room, player_index, song_idx);
            room.players[i].extra_command_queue.push(c);
        }
    }
    Vec::new()
}

fn command_20(
    room: &mut Room,
    sender: &mut CommandSender,
    command: &[u8],
    player_index: usize,
) -> Vec<Vec<u8>> {
    let sticker_id = bi(&command[16..18]) as u16;
    for i in 0..4 {
        if player_index != i && room.players[i].online == 1 {
            let c = sender.command_21(room, player_index, sticker_id);
            room.players[i].extra_command_queue.push(c);
        }
    }
    Vec::new()
}

fn command_22(room: &mut Room, sender: &mut CommandSender, command: &[u8]) -> Vec<Vec<u8>> {
    set_random_code(sender, command);
    room.is_public = command[25];
    if room.is_public == 0 {
        room.round_mode = command[24];
        room.timed_mode = command[26];
    } else {
        room.round_mode = 3;
        room.timed_mode = 1;
        room.set_state(1);
    }
    log::info!(
        "Room `{}` settings changed: public={}, round_mode={}, timed_mode={}",
        room.room_code,
        room.is_public,
        room.round_mode,
        room.timed_mode
    );
    let c11 = sender.command_11(room);
    room.command_queue.push(c11);
    let c13 = sender.command_13(room);
    room.command_queue.push(c13);
    vec![sender.command_0d(room, 1)]
}

fn command_23(
    room: &mut Room,
    sender: &mut CommandSender,
    command: &[u8],
    player_index: usize,
) -> Vec<Vec<u8>> {
    set_random_code(sender, command);
    if room.player_num() < 2 {
        return vec![sender.command_0d(room, 6)];
    }
    if room.state() != 2 {
        return vec![sender.command_0d(room, 5)];
    }
    let voting = bi(&command[24..26]) as u16;
    room.players[player_index].voting = voting;
    log::info!(
        "Player `{}` votes for song `{}`",
        room.players[player_index].name(),
        voting
    );
    let c12 = sender.command_12(room, player_index);
    room.command_queue.push(c12);

    if room.is_all_player_voted() {
        room.make_voting();
        let c13 = sender.command_13(room);
        room.command_queue.push(c13);
    }
    vec![sender.command_0d(room, 1)]
}

#[cfg(test)]
mod flow_tests {
    use super::handle_command;
    use crate::linkplay::protocol::{Player, Room};

    fn pkt(cmd: u8, client_index: u32, fields: &[u8]) -> Vec<u8> {
        let mut raw = vec![0x06, 0x16, cmd, 0x0e];
        raw.extend_from_slice(&0u64.to_le_bytes());
        raw.extend_from_slice(&client_index.to_le_bytes());
        raw.extend_from_slice(&[0, 1, 2, 3, 4, 5, 6, 7]);
        raw.extend_from_slice(fields);
        let pad = 16 - raw.len() % 16;
        raw.extend(std::iter::repeat_n(0u8, pad));
        raw
    }

    fn cmd09(client_index: u32, player_state: u8) -> Vec<u8> {
        let mut f = Vec::new();
        f.extend_from_slice(&0u32.to_le_bytes()); // score
        f.extend_from_slice(&0u32.to_le_bytes()); // timer
        f.extend_from_slice(&[player_state, 0xff, 0, 100, 0, 0]);
        pkt(0x09, client_index, &f)
    }

    fn out_ids(commands: &[Vec<u8>]) -> Vec<u8> {
        commands.iter().map(|c| c[2]).collect()
    }

    fn two_player_private_room() -> Room {
        let mut room = Room::default();
        room.room_id = 1;
        room.room_code = "TEST01".into();
        let mut host = Player::new(0);
        host.player_id = 111;
        host.set_player_name("host");
        let mut guest = Player::new(1);
        guest.player_id = 222;
        guest.set_player_name("guest");
        room.players[0] = host;
        room.players[1] = guest;
        room.host_id = 111;
        room.song_unlock = vec![0xff; crate::constant::LINKPLAY_UNLOCK_LENGTH];
        room.update_song_unlock();
        room
    }

    #[test]
    fn private_room_reaches_song_select_and_ready() {
        let mut room = two_player_private_room();

        // host / guest first packets
        let out = handle_command(&mut room, 0, &cmd09(0, 1));
        assert_eq!(room.state(), 1);
        assert_eq!(out_ids(&out), vec![0x15]);

        let out = handle_command(&mut room, 1, &cmd09(0, 1));
        assert_eq!(room.state(), 1);
        assert_eq!(out_ids(&out), vec![0x15]);

        // both online & ready in a private room -> state 2 (song select)
        let out = handle_command(&mut room, 0, &cmd09(1, 1));
        assert_eq!(room.state(), 2, "room should enter song-select state");
        assert_eq!(out_ids(&out), vec![0x15, 0x12, 0x13, 0x0c]);

        // host selects song idx 10
        let mut f = Vec::new();
        f.extend_from_slice(&10u16.to_le_bytes());
        let out = handle_command(&mut room, 0, &pkt(0x02, 2, &f));
        assert_eq!(room.state(), 3);
        assert_eq!(room.song_idx, 10);
        let last = out.last().expect("reply");
        assert_eq!(last[2], 0x0d);
        assert_eq!(last[24], 0, "song select should be accepted");

        // both ready -> state 4
        let _ = handle_command(&mut room, 0, &cmd09(3, 4));
        assert_eq!(room.state(), 3);
        let _ = handle_command(&mut room, 1, &cmd09(3, 4));
        assert_eq!(room.state(), 4, "both ready should start the song");
    }
}
