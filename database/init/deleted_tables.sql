-- Arcaea Server · MySQL 8.0 删除归档表
--
-- 用于替代旧版独立归档库（arcaea_database_deleted.db）。
-- 列顺序必须与主表完全一致，归档语句使用
--   insert into deleted_x select * from x where ...
-- 因此这里只声明列，不建主键/索引/唯一约束。

create table if not exists deleted_user(
    user_id int,
    name varchar(64) collate utf8mb4_bin,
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
    beyond_boost_gauge double,
    kanae_stored_prog double,
    mp_notification_enabled int,
    insight_state int,
    custom_banner text,
    is_allow_marketing_email int,
    is_profile_public int,
    showcase_characters text
);

create table if not exists deleted_friend(
    user_id_me int,
    user_id_other int
);

create table if not exists deleted_best_score(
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
    rating double,
    score_v2 double
);

create table if not exists deleted_unindexed_best_score(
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
    rating double,
    score_v2 double
);

create table if not exists deleted_user_char(
    user_id int,
    character_id int,
    level int,
    exp double,
    is_uncapped int,
    is_uncapped_override int,
    skill_flag int
);

create table if not exists deleted_user_char_full(
    user_id int,
    character_id int,
    level int,
    exp double,
    is_uncapped int,
    is_uncapped_override int,
    skill_flag int
);

create table if not exists deleted_recent30(
    user_id int,
    r_index int,
    time_played bigint,
    song_id varchar(128) collate utf8mb4_bin,
    difficulty int,
    score int,
    shiny_perfect_count int,
    perfect_count int,
    near_count int,
    miss_count int,
    health int,
    modifier int,
    clear_type int,
    rating double
);

create table if not exists deleted_user_world(
    user_id int,
    map_id varchar(128) collate utf8mb4_bin,
    curr_position int,
    curr_capture double,
    is_locked int
);

create table if not exists deleted_user_item(
    user_id int,
    item_id varchar(128) collate utf8mb4_bin,
    type varchar(64) collate utf8mb4_bin,
    amount int
);

create table if not exists deleted_user_save(
    user_id int,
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

create table if not exists deleted_user_present(
    user_id int,
    present_id varchar(128) collate utf8mb4_bin
);

create table if not exists deleted_user_redeem(
    user_id int,
    code varchar(64) collate utf8mb4_bin
);

create table if not exists deleted_user_course(
    user_id int,
    course_id varchar(128) collate utf8mb4_bin,
    high_score int,
    best_clear_type int
);

create table if not exists deleted_user_mission(
    user_id int,
    mission_id varchar(128) collate utf8mb4_bin,
    status int
);

create table if not exists deleted_user_kvdata(
    user_id int,
    class varchar(64) collate utf8mb4_bin,
    kv_key varchar(128) collate utf8mb4_bin,
    idx int,
    value varchar(255)
);

create table if not exists deleted_user_role(
    user_id int,
    role_id varchar(64) collate utf8mb4_bin
);
