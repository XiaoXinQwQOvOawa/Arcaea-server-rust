-- Arcaea Server · MySQL 8.0 schema
-- 单库结构：主表沿用原名，日志表使用 log_ 前缀，删除归档表使用 deleted_ 前缀。
-- 所有毫秒时间戳统一使用 BIGINT；字符串主键使用 utf8mb4_bin 保持大小写敏感。

create table if not exists config(
    id varchar(64) collate utf8mb4_bin primary key,
    value text
);

create table if not exists user(
    user_id int primary key,
    name varchar(64) collate utf8mb4_bin unique,
    password varchar(128),
    join_date varchar(20),
    user_code varchar(16) collate utf8mb4_bin,
    rating_ptt double,
    character_id int,
    is_skill_sealed int,
    is_char_uncapped int,
    is_char_uncapped_override int,
    is_hide_rating int,
    song_id varchar(128) collate utf8mb4_bin,
    difficulty int,
    score int,
    shiny_perfect_count int,
    perfect_count int,
    near_count int,
    miss_count int,
    health int,
    modifier int,
    time_played bigint,
    clear_type int,
    rating double,
    favorite_character int,
    max_stamina_notification_enabled int,
    current_map varchar(255) collate utf8mb4_bin,
    ticket int,
    prog_boost int,
    email varchar(255) collate utf8mb4_bin,
    world_rank_score bigint,
    ban_flag varchar(64),
    next_fragstam_ts bigint,
    max_stamina_ts bigint,
    stamina int,
    world_mode_locked_end_ts bigint,
    beyond_boost_gauge double default 0,
    kanae_stored_prog double default 0,
    mp_notification_enabled int default 1,
    insight_state int default 4,
    custom_banner text,
    is_allow_marketing_email int default 0,
    is_profile_public int default 0,
    showcase_characters text,
    key user_code (user_code)
);

create table if not exists login(
    id bigint auto_increment primary key,
    access_token varchar(255) collate utf8mb4_bin not null,
    user_id int not null,
    login_time bigint,
    login_ip varchar(64),
    login_device varchar(128),
    unique key login_token (access_token, user_id),
    key login_user (user_id, login_time)
);

create table if not exists friend(
    user_id_me int,
    user_id_other int,
    primary key (user_id_me, user_id_other)
);

create table if not exists best_score(
    user_id int,
    song_id varchar(128) collate utf8mb4_bin,
    difficulty int,
    score int,
    shiny_perfect_count int,
    perfect_count int,
    near_count int,
    miss_count int,
    health int,
    modifier int,
    time_played bigint,
    best_clear_type int,
    clear_type int,
    rating double default 0,
    score_v2 double default 0,
    primary key (user_id, song_id, difficulty),
    key best_score_1 (song_id, difficulty)
);

create table if not exists unindexed_best_score(
    user_id int,
    song_id varchar(128) collate utf8mb4_bin,
    difficulty int,
    score int,
    shiny_perfect_count int,
    perfect_count int,
    near_count int,
    miss_count int,
    health int,
    modifier int,
    time_played bigint,
    best_clear_type int,
    clear_type int,
    rating double default 0,
    score_v2 double default 0,
    primary key (user_id, song_id, difficulty),
    key unindexed_best_score_1 (song_id, difficulty)
);

create table if not exists user_char(
    user_id int,
    character_id int,
    level int,
    exp double,
    is_uncapped int,
    is_uncapped_override int,
    skill_flag int,
    primary key (user_id, character_id)
);

create table if not exists user_char_full(
    user_id int,
    character_id int,
    level int,
    exp double,
    is_uncapped int,
    is_uncapped_override int,
    skill_flag int,
    primary key (user_id, character_id)
);

create table if not exists characters(
    character_id int primary key,
    name varchar(128),
    max_level int,
    frag1 double,
    prog1 double,
    overdrive1 double,
    frag20 double,
    prog20 double,
    overdrive20 double,
    frag30 double,
    prog30 double,
    overdrive30 double,
    skill_id varchar(64),
    skill_unlock_level int,
    skill_requires_uncap int,
    skill_id_uncap varchar(64),
    char_type int,
    is_uncapped int
);

create table if not exists char_item(
    character_id int,
    item_id varchar(128) collate utf8mb4_bin,
    type varchar(64) collate utf8mb4_bin,
    amount int,
    primary key (character_id, item_id, type)
);

create table if not exists recent30(
    user_id int,
    r_index int,
    time_played bigint,
    song_id varchar(128) collate utf8mb4_bin,
    difficulty int,
    score int default 0,
    shiny_perfect_count int default 0,
    perfect_count int default 0,
    near_count int default 0,
    miss_count int default 0,
    health int default 0,
    modifier int default 0,
    clear_type int default 0,
    rating double default 0,
    primary key (user_id, r_index)
);

create table if not exists user_world(
    user_id int,
    map_id varchar(128) collate utf8mb4_bin,
    curr_position int,
    curr_capture double,
    is_locked int,
    primary key (user_id, map_id)
);

create table if not exists songplay_token(
    token varchar(255) collate utf8mb4_bin primary key,
    user_id int,
    song_id varchar(128) collate utf8mb4_bin,
    difficulty int,
    course_id varchar(128) collate utf8mb4_bin,
    course_state int,
    course_score int,
    course_clear_type int,
    stamina_multiply int,
    fragment_multiply int,
    prog_boost_multiply int,
    beyond_boost_gauge_usage int,
    skill_cytusii_flag varchar(32),
    skill_chinatsu_flag varchar(32),
    invasion_flag int
);

create table if not exists item(
    item_id varchar(128) collate utf8mb4_bin,
    type varchar(64) collate utf8mb4_bin,
    is_available int,
    primary key (item_id, type)
);

create table if not exists user_item(
    user_id int,
    item_id varchar(128) collate utf8mb4_bin,
    type varchar(64) collate utf8mb4_bin,
    amount int,
    primary key (user_id, item_id, type)
);

create table if not exists purchase(
    purchase_name varchar(255) collate utf8mb4_bin primary key,
    price int,
    orig_price int,
    discount_from bigint,
    discount_to bigint,
    discount_reason text
);

create table if not exists purchase_item(
    purchase_name varchar(255) collate utf8mb4_bin,
    item_id varchar(128) collate utf8mb4_bin,
    type varchar(64) collate utf8mb4_bin,
    amount int,
    primary key (purchase_name, item_id, type)
);

create table if not exists user_save(
    user_id int primary key,
    scores_data longtext,
    clearlamps_data longtext,
    clearedsongs_data longtext,
    unlocklist_data longtext,
    installid_data longtext,
    devicemodelname_data longtext,
    story_data longtext,
    createdAt bigint,
    finalestate_data longtext
);

create table if not exists present(
    present_id varchar(128) collate utf8mb4_bin primary key,
    expire_ts bigint,
    description text
);

create table if not exists user_present(
    user_id int,
    present_id varchar(128) collate utf8mb4_bin,
    primary key (user_id, present_id)
);

create table if not exists present_item(
    present_id varchar(128) collate utf8mb4_bin,
    item_id varchar(128) collate utf8mb4_bin,
    type varchar(64) collate utf8mb4_bin,
    amount int,
    primary key (present_id, item_id, type)
);

create table if not exists chart(
    song_id varchar(128) collate utf8mb4_bin primary key,
    name varchar(255),
    rating_pst int default -1,
    rating_prs int default -1,
    rating_ftr int default -1,
    rating_byn int default -1,
    rating_etr int default -1
);

create table if not exists redeem(
    code varchar(191) collate utf8mb4_bin primary key,
    type int
);

create table if not exists user_redeem(
    user_id int,
    code varchar(191) collate utf8mb4_bin,
    primary key (user_id, code)
);

create table if not exists redeem_item(
    code varchar(191) collate utf8mb4_bin,
    item_id varchar(128) collate utf8mb4_bin,
    type varchar(64) collate utf8mb4_bin,
    amount int,
    primary key (code, item_id, type)
);

create table if not exists role(
    role_id varchar(64) collate utf8mb4_bin primary key,
    caption text
);

create table if not exists user_role(
    user_id int,
    role_id varchar(64) collate utf8mb4_bin,
    primary key (user_id, role_id)
);

create table if not exists power(
    power_id varchar(64) collate utf8mb4_bin primary key,
    caption text
);

create table if not exists role_power(
    role_id varchar(64) collate utf8mb4_bin,
    power_id varchar(64) collate utf8mb4_bin,
    primary key (role_id, power_id)
);

create table if not exists api_login(
    user_id int,
    token varchar(255) collate utf8mb4_bin,
    login_time bigint,
    login_ip varchar(64),
    primary key (user_id, token)
);

create table if not exists course(
    course_id varchar(128) collate utf8mb4_bin primary key,
    course_name varchar(255),
    dan_name varchar(255),
    style int,
    gauge_requirement text,
    flag_as_hidden_when_requirements_not_met int,
    can_start int
);

create table if not exists user_course(
    user_id int,
    course_id varchar(128) collate utf8mb4_bin,
    high_score int,
    best_clear_type int,
    primary key (user_id, course_id)
);

create table if not exists course_chart(
    course_id varchar(128) collate utf8mb4_bin,
    song_id varchar(128) collate utf8mb4_bin,
    difficulty int,
    flag_as_hidden int,
    song_index int,
    primary key (course_id, song_index)
);

create table if not exists course_requirement(
    course_id varchar(128) collate utf8mb4_bin,
    required_id varchar(128) collate utf8mb4_bin,
    primary key (course_id, required_id)
);

create table if not exists course_item(
    course_id varchar(128) collate utf8mb4_bin,
    item_id varchar(128) collate utf8mb4_bin,
    type varchar(64) collate utf8mb4_bin,
    amount int,
    primary key (course_id, item_id, type)
);

create table if not exists user_mission(
    user_id int,
    mission_id varchar(128) collate utf8mb4_bin,
    status int,
    primary key (user_id, mission_id)
);

-- 键值对。MySQL 中 key 是保留字，列名改为 kv_key。
create table if not exists user_kvdata(
    user_id int,
    class varchar(64) collate utf8mb4_bin,
    kv_key varchar(128) collate utf8mb4_bin,
    idx int,
    value varchar(255),
    primary key (user_id, class, kv_key, idx)
);

-- 网页端邀请码
create table if not exists invite_code(
    code varchar(191) collate utf8mb4_bin primary key,
    created_at bigint,
    created_by int,
    used_by int,
    used_at bigint,
    note text,
    key invite_code_used_by (used_by)
);

-- 网页端通知（管理员公告）
create table if not exists web_notification(
    id bigint auto_increment primary key,
    title varchar(255) not null,
    body text not null,
    created_by int,
    created_at bigint not null,
    is_active int not null default 1
);

create table if not exists web_notification_read(
    notification_id int not null,
    user_id int not null,
    read_at bigint not null,
    primary key (notification_id, user_id),
    key web_notification_read_user (user_id)
);

-- 网页端密码重置令牌（只保存 SHA-256 散列）
create table if not exists web_password_reset(
    id bigint auto_increment primary key,
    user_id int not null,
    token_hash varchar(255) collate utf8mb4_bin not null unique,
    created_at bigint not null,
    expires_at bigint not null,
    used_at bigint,
    key web_password_reset_user (user_id)
);

-- 网页端封禁记录
-- ban_source：manual = 手动封禁；auto_lending = 服务端登录风控（疑似账号出借）
create table if not exists web_ban_record(
    id bigint auto_increment primary key,
    user_id int not null,
    reason varchar(512) not null default '',
    ban_type varchar(32) not null default 'permanent',
    duration_days int not null default 0,
    banned_by int,
    banned_at bigint not null,
    expires_at bigint not null default 0,
    is_active int not null default 1,
    ban_source varchar(32) not null default 'manual',
    key web_ban_record_user (user_id, is_active)
);

-- 登录风控 IP 归属地缓存
create table if not exists web_ip_city(
    ip varchar(64) collate utf8mb4_bin primary key,
    city varchar(128) not null default '',
    region varchar(128) not null default '',
    country varchar(128) not null default '',
    checked_at bigint not null
);

-- 网页端封禁申诉（user_id 唯一：每个账号只能提交一次申诉）
create table if not exists web_ban_appeal(
    id bigint auto_increment primary key,
    user_id int not null unique,
    ban_record_id int,
    content text not null,
    contact varchar(255) not null default '',
    status varchar(32) not null default 'pending',
    created_at bigint not null,
    created_ip varchar(64) not null default '',
    handled_at bigint,
    handled_by int,
    admin_note text,
    notified_at bigint,
    key web_ban_appeal_status (status, created_at)
);

-- 歌曲下载 token（原内存库）
create table if not exists download_token(
    user_id int,
    song_id varchar(128) collate utf8mb4_bin,
    file_name varchar(255) collate utf8mb4_bin,
    token varchar(255) collate utf8mb4_bin,
    time bigint,
    primary key (user_id, song_id, file_name),
    key download_token_1 (song_id, file_name),
    key download_token_time (time)
);

-- 内容包下载 token（原内存库）
create table if not exists bundle_download_token(
    token varchar(255) collate utf8mb4_bin primary key,
    file_path varchar(512),
    time bigint,
    device_id varchar(128),
    key bundle_download_token_time (time)
);

-- Link Play 邀请通知（原内存库）
create table if not exists notification(
    user_id int,
    id int,
    type varchar(32),
    content varchar(255),
    sender_user_id int,
    sender_name varchar(64),
    timestamp bigint,
    primary key (user_id, id)
);

-- QQ Bot 绑定
create table if not exists bot_bind(
    user_code varchar(16) collate utf8mb4_bin primary key,
    user_id int,
    qq_id varchar(32),
    name varchar(64),
    bind_time bigint
);

create table if not exists bot_bind_request(
    token varchar(255) collate utf8mb4_bin primary key,
    user_code varchar(16) collate utf8mb4_bin,
    user_id int,
    qq_id varchar(32),
    status varchar(16),
    created_at bigint
);

create table if not exists bot_bind_attempt(
    qq_id varchar(32) collate utf8mb4_bin primary key,
    count int default 0,
    banned int default 0,
    updated_at bigint
);
