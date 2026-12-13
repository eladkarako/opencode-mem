::@echo off

::------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------
:: updates cargo once (for Cargo.lock)
:: updates local rust components in Windows and WSL.
:: clean and build on Windows for Windows (x86_64 and cross targets), and in WSL for Android NDK and Linux.
:: run __01_update_clean_test.cmd first: it cleans and tests on Windows and WSL.
::
:: local ONNX embeddings need a static ONNX Runtime archive under
:: vendor\ort-sys-ocmem\onnxruntime\<target-triple>\. Windows x64 and ARM64
:: (MSVC), Linux x86_64 and Linux ARM64 (glibc) have one. Every other target is
:: built with --no-default-features, so it uses remote or builtin/hash embeddings
:: and never tries to download an ONNX Runtime binary from the network.
::
:: Windows ARM64 additionally needs the ARM64 MSVC tools and a clang on PATH:
:: the `ring` crate (via rustls) refuses to build for aarch64-pc-windows-msvc
:: with cl.exe. Visual Studio ships one under VC\Tools\Llvm\x64\bin.
::------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------


chcp 65001 1>nul 2>nul
set "LANG=en_US.UTF-8"
set "LANGUAGE=en_US"
set "LC_CTYPE=en_US.UTF-8"
set "LC_NUMERIC=en_US.UTF-8"
set "LC_TIME=en_US.UTF-8"
set "LC_COLLATE=en_US.UTF-8"
set "LC_MONETARY=en_US.UTF-8"
set "LC_MESSAGES=en_US.UTF-8"
set "LC_PAPER=en_US.UTF-8"
set "LC_NAME=en_US.UTF-8"
set "LC_ADDRESS=en_US.UTF-8"
set "LC_TELEPHONE=en_US.UTF-8"
set "LC_MEASUREMENT=en_US.UTF-8"
set "LC_IDENTIFICATION=en_US.UTF-8"
set "LC_ALL=en_US.UTF-8"
set "TZ=UTC"

pushd "%~sdp0"


::------------------ run once, on Windows for all builds/tests.
cargo update
cargo install cargo-edit
cargo upgrade --incompatible allow
cargo update
::
:: note: the vendored ort-sys is 2.0.0-rc.15. If `cargo upgrade` moves `ort`
:: past that version, pin it back before building:
::   cargo update -p ort --precise 2.0.0-rc.15


::------------------ builds only; run __01_update_clean_test.cmd for tests.


::  ███████████     █████  █████    █████    █████          ██████████  
:: ░░███░░░░░███   ░░███  ░░███    ░░███    ░░███          ░░███░░░░███ 
::  ░███    ░███    ░███   ░███     ░███     ░███           ░███   ░░███
::  ░██████████     ░███   ░███     ░███     ░███           ░███    ░███
::  ░███░░░░░███    ░███   ░███     ░███     ░███           ░███    ░███
::  ░███    ░███    ░███   ░███     ░███     ░███      █    ░███    ███ 
::  ███████████     ░░████████      █████    ███████████    ██████████  
:: ░░░░░░░░░░░       ░░░░░░░░      ░░░░░    ░░░░░░░░░░░    ░░░░░░░░░░   


::------------------ this should be done once, here, for both building on Windows and WSL.
cargo clean


::------------------ update toolchains and components (Windows)
rustup update

::---------------------------------------------------------------- build for Windows (on Windows)
rustup target add   x86_64-pc-windows-msvc   i686-pc-windows-msvc  aarch64-pc-windows-msvc
::------------------ x64: local embeddings, ONNX Runtime linked statically, no DLL.
title x86_64-pc-windows-msvc
cargo build  --release  --target   x86_64-pc-windows-msvc
::------------------ ARM64: local embeddings too. Needs clang on PATH (see top of file).
title aarch64-pc-windows-msvc
cargo build  --release  --target   aarch64-pc-windows-msvc
::------------------ no static ONNX Runtime archive for 32-bit x86: drop local embeddings.
title i686-pc-windows-msvc
cargo build  --release  --target   i686-pc-windows-msvc   --no-default-features



::------------------------------------------- on Linux (WSL). set +o pipefail not fail on pipe. set +o errexit no exit on error.
set "ARGS="
::------------------ continue (do not exit) even if pipeline command fails.
set "ARGS=%ARGS% set +o pipefail ;"
::------------------ continue (do not exit) even if there is an error (exit code != 0).
set "ARGS=%ARGS% set +o errexit ;"
::------------------ print each command before executing (debug mode).
set "ARGS=%ARGS% set -o xtrace ;"
::------------------ allow WSL to load.
set "ARGS=%ARGS% sleep 5 ;"
::------------------ apply profile/user custom stuff and path (`bash -lc` does that already. if missing rustup won't be found in PATH)
set "ARGS=%ARGS% source ~/.profile ;"
set "ARGS=%ARGS% source ~/.bashrc ;"
::------------------ update toolchains and components (WSL - Linux)
set "ARGS=%ARGS% rustup update ;"
::------------------ Android NDK 30.0.16248370 SDK v21 (no local ONNX backend)
set "ARGS=%ARGS% rustup target add   aarch64-linux-android   i686-linux-android  x86_64-linux-android  armv7-linux-androideabi ;"
set "ARGS=%ARGS% cargo build  --release  --no-default-features  --target   aarch64-linux-android ;"
set "ARGS=%ARGS% cargo build  --release  --no-default-features  --target   i686-linux-android ;"
set "ARGS=%ARGS% cargo build  --release  --no-default-features  --target   x86_64-linux-android ;"
set "ARGS=%ARGS% cargo build  --release  --no-default-features  --target   armv7-linux-androideabi ;"
::------------------ Linux (gnu) - x86_64 and aarch64 have bundled static ONNX Runtime archives
set "ARGS=%ARGS% rustup target add  aarch64-unknown-linux-gnu  i686-unknown-linux-gnu  x86_64-unknown-linux-gnu  armv7-unknown-linux-gnueabi  armv7-unknown-linux-gnueabihf ;"
set "ARGS=%ARGS% cargo build  --release  --target   aarch64-unknown-linux-gnu ;"
set "ARGS=%ARGS% cargo build  --release  --no-default-features  --target   i686-unknown-linux-gnu ;"
set "ARGS=%ARGS% cargo build  --release  --target   x86_64-unknown-linux-gnu ;"
set "ARGS=%ARGS% cargo build  --release  --no-default-features  --target   armv7-unknown-linux-gnueabi ;"
set "ARGS=%ARGS% cargo build  --release  --no-default-features  --target   armv7-unknown-linux-gnueabihf ;"
::------------------ Linux (musl) - the glibc archive cannot be used here
set "ARGS=%ARGS% rustup target add  aarch64-unknown-linux-musl  i686-unknown-linux-musl  x86_64-unknown-linux-musl  armv7-unknown-linux-musleabi  armv7-unknown-linux-musleabihf ;"
set "ARGS=%ARGS% cargo build  --release  --no-default-features  --target   aarch64-unknown-linux-musl ;"
set "ARGS=%ARGS% cargo build  --release  --no-default-features  --target   i686-unknown-linux-musl ;"
set "ARGS=%ARGS% cargo build  --release  --no-default-features  --target   x86_64-unknown-linux-musl ;"
set "ARGS=%ARGS% cargo build  --release  --no-default-features  --target   armv7-unknown-linux-musleabi ;"
set "ARGS=%ARGS% cargo build  --release  --no-default-features  --target   armv7-unknown-linux-musleabihf ;"

title linux
call wsl bash -lc "%ARGS%"


pause
exit /b 0
