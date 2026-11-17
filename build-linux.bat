@echo off
setlocal enabledelayedexpansion
chcp 65001 >nul
cd /d "%~dp0"

set "PATH=%USERPROFILE%\.cargo\bin;%PATH%"

REM ---- locate zig (winget package dir, then PATH alias) ----
if not defined ZIG_EXE (
  for /d %%D in ("%LOCALAPPDATA%\Microsoft\WinGet\Packages\zig.zig_*") do (
    for /d %%V in ("%%D\zig-*") do (
      if exist "%%V\zig.exe" set "ZIG_EXE=%%V\zig.exe"
    )
  )
)
if not defined ZIG_EXE (
  for /f "delims=" %%Z in ('where zig 2^>nul') do set "ZIG_EXE=%%Z"
)
if not defined ZIG_EXE (
  echo [ERROR] zig not found. Install it first:  winget install zig.zig
  exit /b 1
)
for %%I in ("%ZIG_EXE%") do set "PATH=%%~dpI;%PATH%"
echo [1/4] zig: %ZIG_EXE%

where rustc >nul 2>nul
if errorlevel 1 (
  echo [ERROR] Rust toolchain not found. Install from https://rustup.rs
  exit /b 1
)

REM ---- rust target (static musl) ----
rustup target add x86_64-unknown-linux-musl >nul 2>nul
if errorlevel 1 (
  echo [ERROR] failed to add target x86_64-unknown-linux-musl
  exit /b 1
)
echo [2/4] target x86_64-unknown-linux-musl ready

REM ---- cargo-zigbuild ----
if not exist "%USERPROFILE%\.cargo\bin\cargo-zigbuild.exe" (
  echo [3/4] installing cargo-zigbuild ...
  cargo install cargo-zigbuild --locked
  if errorlevel 1 exit /b 1
) else (
  echo [3/4] cargo-zigbuild ready
)

REM ---- build + copy the binary to project root ----
echo [4/4] building release binary ...
cargo zigbuild --release --target x86_64-unknown-linux-musl
if errorlevel 1 exit /b 1

copy /y "target\x86_64-unknown-linux-musl\release\arcaea-server" "arcaea-server" >nul
if errorlevel 1 (
  echo [ERROR] failed to copy the binary
  exit /b 1
)

echo.
echo Done: %~dp0arcaea-server
certutil -hashfile "arcaea-server" SHA256 | findstr /v ":"
exit /b 0
