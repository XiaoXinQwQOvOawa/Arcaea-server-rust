-- Arcaea Server · MySQL 8.0 日志表
-- 单库结构，统一使用 log_ 前缀。

create table if not exists log_cache(
    cache_key varchar(64) collate utf8mb4_bin primary key,
    value text,
    expire_time bigint
);

create table if not exists log_user_score(
    user_id int,
    song_id varchar(128) collate utf8mb4_bin,
    difficulty int,
    time_played bigint,
    score int,
    shiny_perfect_count int,
    perfect_count int,
    near_count int,
    miss_count int,
    health int,
    modifier int,
    clear_type int,
    rating double,
    primary key (user_id, song_id, difficulty, time_played),
    key log_user_score_1 (song_id, difficulty),
    key log_user_score_2 (time_played)
);

create table if not exists log_unindexed_score(
    user_id int,
    song_id varchar(128) collate utf8mb4_bin,
    difficulty int,
    time_played bigint,
    score int,
    shiny_perfect_count int,
    perfect_count int,
    near_count int,
    miss_count int,
    health int,
    modifier int,
    clear_type int,
    rating double,
    primary key (user_id, song_id, difficulty, time_played),
    key log_unindexed_score_1 (song_id, difficulty),
    key log_unindexed_score_2 (time_played)
);

create table if not exists log_user_rating(
    user_id int,
    time bigint,
    rating_ptt double,
    primary key (user_id, time)
);

create table if not exists log_user_rating_history(
    id bigint auto_increment primary key,
    user_id int,
    time bigint,
    rating_ptt double,
    key log_user_rating_history_1 (user_id, time)
);
