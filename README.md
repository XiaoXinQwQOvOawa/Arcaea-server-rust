# Arcaea Server Rust

- Web：axum 0.8 + tokio
- 数据库：sqlx（MySQL）
- 联机：Link Play UDP/TCP 服务器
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

1. 复制 `config.example.toml` 为 `config.toml`
2. 准备数据目录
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

## 开发验证

```bash
cargo check
cargo clippy -- -D warnings
cargo build --release
./target/release/arcaea-server --check
```

运行时验证需可连接的 MySQL：用空库启动会自动建表灌数据，随后可用游戏客户端
注册/登录/打分流程确认，PHP 后台的刷新标记也会被本服务轮询执行。