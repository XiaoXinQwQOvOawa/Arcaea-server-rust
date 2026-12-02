# Arcaea Server Rust

## 依赖

- Rust stable（[rustup](https://rustup.rs)）
- Windows 原生构建：MSVC Build Tools
- Linux 静态交叉构建（可选）：`zig`、`cargo-zigbuild`

`vendor/sqlx-mysql` 是本地补丁，`Cargo.toml` 里已配置 `[patch.crates-io]`，直接构建即可。

前端仓库：<https://github.com/XiaoXinQwQOvOawa/Arcaea-server-web>

## Windows

```bash
cargo build --release
```

产物：`target\release\arcaea-server.exe`。

## Linux x86_64（musl 静态）

无需 WSL，在 Windows 上交叉编译：

```bash
winget install zig.zig
cargo install cargo-zigbuild --locked
rustup target add x86_64-unknown-linux-musl
cargo zigbuild --release --target x86_64-unknown-linux-musl
```

或者直接运行根目录的 `build-linux.bat`，它会自动检查并安装上述工具，构建完成后把二进制复制到根目录 `arcaea-server`。

产物：`target\x86_64-unknown-linux-musl\release\arcaea-server`（静态链接，可直接上传 Debian）。

## 协议

本项目使用 [GPL-3.0](LICENSE) 协议。
