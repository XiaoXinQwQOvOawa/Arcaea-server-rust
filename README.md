# Arcaea Server (Rust)

Arcaea 私服服务端，Python 版（Flask + PyMySQL + Link Play socketserver）的 Rust 迁移实现。
数据库表结构、HTTP API、游戏协议与 Python 版完全兼容，可直接对接现有 MySQL 库与 PHP 管理后台。

- Web：axum 0.8 + tokio
- 数据库：sqlx（MySQL），复用 `database/init/*.sql` 建表脚本
- 联机：内置 Link Play UDP/TCP 服务器（tokio task，替代 Python 的子进程）
- 配置：`config.toml`（`config.example.toml` 为带注释的示例）

## 构建

```bash
cargo build --release
```

产物：`target/release/arcaea-server`（Windows 为 `arcaea-server.exe`）。

需要 Rust stable（本机通过 rustup 安装）与 MSVC Build Tools。

构建 Linux x86_64 静态二进制（无需 WSL）：安装 `zig`（`winget install zig.zig`）与
`cargo-zigbuild` 后双击/运行根目录的 `build-linux.bat`，产物会复制到根目录
`arcaea-server`（musl 静态链接，可直接上传 Debian）。

## 运行

1. 复制 `config.example.toml` 为 `config.toml`，按需修改（字段与 Python 版 Config 同名）。
   本仓库根目录的 `config.toml` 是从原 `config.py` 自动转换的实际部署配置（已 gitignore）。
2. 准备数据目录（可与 Python 版共用同一套文件）：
   - `database/init/`：建表 SQL、`packs.json`、`singles.json`、`courses.json`、`arc_data.json`
   - `database/map/`：世界模式地图 JSON
   - `database/songs/`：歌曲资源与 `songlist`
   - `database/bundle/`：内容包 JSON/`*.cb`
   - `static/favicon.ico`
3. 启动：

```bash
./arcaea-server --config config.toml
```

其他参数：

- `--check`：加载配置并打印关键项后退出（不需要数据库）
- 环境变量 `ARCAEA_SERVER_CONFIG` 可指定配置文件路径

启动流程与 Python 版一致：创建数据库（可选）→ 建表 → 首次建库时灌入基础数据 →
版本比对与原地升级 → 世界地图/歌曲/内容包缓存初始化 → 启动 HTTP、Link Play 服务器
与 PHP 后台刷新标记轮询。

## 与 Python 版的差异

- `config.py` → `config.toml`（Rust 无法 import Python 模块）。
- `DEPLOY_MODE`（gevent/waitress/gunicorn）不再适用：单一 tokio 服务器；字段保留但忽略。
- Link Play 子服务器随主进程启动（配置 `set_linkplay_server_as_sub_process = true`），
  不再使用 multiprocessing；主服仍通过 127.0.0.1 TCP + AES-GCM 与其通信，协议不变。
- 未移植：`REMOTE_DOWNLOAD_MODE = "s3"`（配置后返回 ConfigError）、旧版 SQLite 自动导入。
- 日志：Python 的 error/info/warning 三个 RotatingFileHandler 合并为 `log/server.log`
  （1MB 轮转、保留 1 份备份），控制台按 `allow_info_log`/`allow_warning_log` 调整级别。
- `public/` PHP 管理后台不变；它直接读写 MySQL，并通过 `config` 表中的
  `admin_cache_refresh_*` 标记触发本服务的缓存刷新（轮询间隔 `cache_refresh_poll_interval`）。
- 世界模式地图按 JSON 中的 `available_from` / `available_to` 过滤：过期或尚未开始的
  限时活动图不会出现在 `/world/map/me` 与 `/user/me` 的 `curr_available_maps` 中，
  也不能通过 `/world/map/me` POST 进入；常驻图（`-1` / `9999999999999`）不受影响。
- HTTPS 直连未内置：请用 nginx/CDN 终止 TLS（`ssl_cert`/`ssl_key` 仅保留兼容）。

## API 一览（与 Python 版逐路由对齐）

游戏 API（每个 `game_api_prefix` 前缀下）：
`/auth/login`、`/user`、`/account_nya`、`/user/me`（含 toggle_invasion/character/uncap/exp/save/profile/setting/request_delete）、
`/friend/me`（add/delete）、`/score/token`（world/course）、`/score/song`（POST 上传、GET TOP20、/me、/friend）、
`/world/map/me`（GET/POST、`/{map_id}`）、`/purchase/bundle/{pack,single,bundle}`、`/purchase/me/{pack,item,stamina,fragment,redeem}`、
`/present/me`（claim）、`/course/me`、`/mission/me/{clear,claim}`、`/game/info`、`/game/content_bundle`、
`/notification/me`、`/serve/download/me/song`、`/finale/*`、`/insight/me/complete/*`、`/unlock/me/*`、
`/applog/me/log`、`/compose/aggregate`、`/multiplayer/*`（房间/邀请/匹配）。

根路由：`/`、`/favicon.ico`、`/download/<path>`、`/bundle_download/<token>`、`/admin/refresh/<task>`。

管理 API（`/api/v1`，Header `Token` + 角色权限）：`token`、`users`（b30/best/r30/role/rating）、
`songs`（含排行榜）、`system/operations`、`items`、`purchases`（含 items PATCH）、`presents`、
`redeems`、`characters`（含 cores PATCH）、`bot`（by-code/recent/score-history）、`bot/bind`、`multiplay/rooms`。

## 本地 sqlx-mysql 补丁（重要）

数据库 schema 中大量标识符列使用 `collate utf8mb4_bin`。MySQL 会给这类列打上
`BINARY` 标志，upstream sqlx-mysql 会把它当作 `VARBINARY` 而拒绝解码成 `String`。
项目在 `vendor/sqlx-mysql` 放置了原版 0.8.6 的单点补丁（`src/types/str.rs`
的 `compatible()`：允许 VarChar/String/VarString/Enum 带 BINARY 标志，仍拒绝真正的
BLOB），并通过根 `Cargo.toml` 的 `[patch.crates-io]` 生效。升级 sqlx 后需要同步
更新该 vendored 目录并重新打补丁。

## 开发验证

```bash
cargo check
cargo clippy -- -D warnings
cargo build --release
./target/release/arcaea-server --check
```

运行时验证需可连接的 MySQL：用空库启动会自动建表灌数据，随后可用游戏客户端
注册/登录/打分流程确认，PHP 后台的刷新标记也会被本服务轮询执行。