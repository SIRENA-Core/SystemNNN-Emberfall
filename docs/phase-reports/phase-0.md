# Phase 0 实施记录：构建基线、仓库治理与 macOS→Android 工具链打通

- 日期：2026-12-17
- 状态：完成并通过真机验收
- 对应计划：`docs/rust-wgpu-migration-plan.md` Phase 0（相关决策 D9、D11、D13）
- 提交：见本文件所在提交（`build: 完成 Phase 0 Rust 工作区与跨平台 Android 构建基线`）

## 1. 完成内容

### 1.1 C++ 构建修正与 C ABI 骨架
- `core/CMakeLists.txt`：`nnn-script-core`、`nnn-image-core`、`nnn-archive-core` 补 `POSITION_INDEPENDENT_CODE ON`。
- 新增 `platform/ffi/`：
  - `CMakeLists.txt`：聚合 `core` + `platform/render` + `platform/scene`（`BUILD_TESTING=OFF`、PIC ON），统一把静态库输出到 `${CMAKE_BINARY_DIR}/lib`；产出 `emberfall-ffi` 静态库；可选 `EMBERFALL_FFI_BUILD_SMOKE` 构建 C 头冒烟。
  - `emberfall_c.h` / `emberfall_c.cpp`：Phase 0 骨架——`EF_ABI_VERSION=1`、`ef_abi_version()`、`ef_version_string()`、`ef_runtime_create/ef_runtime_fork/ef_runtime_free`（封装 `nnn::RuntimeContext` 的 `shared_ptr`，catch-all 转 `ef_status`）、线程局部 `ef_last_error()`、`ef_bytes` + `ef_bytes_free()`（malloc 约定）、句柄前向声明、线程/异常/所有权契约注释、C/C++ 静态断言宏与 `ef_bytes` 布局断言。
  - `tests/header_smoke.c`：C11 编译验证。

### 1.2 仓库治理
- 根 `.gitignore` 白名单放行：`/docs/`、`/crates/`、`/.cargo/`、`Cargo.toml`、`Cargo.lock`、`rust-toolchain.toml`、`deny.toml`。
- `README.md` 增补方案文档链接。
- `platform/scene/CMakeLists.txt`：删除两处作者机器路径候选（`/home/rooboko/...`），`SYSTEMNNN_DESKTOP` 默认改为 `~/Desktop`。
- 新增 `rust-toolchain.toml`（1.96.0）、`deny.toml`、`.cargo/config.toml`。
- 已安装并使用 `cargo-deny 0.22.3`、`cargo-audit 0.23.0`。

### 1.3 Android 跨平台构建与 FFmpeg（D9）
- `platform/android/build_player.py`：
  - 后台保留原 Windows/WSL 流程（`os.name == "nt"`）；POSIX 新增原生 macOS/Linux 流程：本机 cmake、NDK 工具链、SDK/JDK/NDK/build-tools 自动探测（`ANDROID_SDK_ROOT`/`ANDROID_HOME`、`JAVA_HOME`、`SYSTEMNNN_NDK`，缺省 macOS `~/Library/Android/sdk`，NDK 选 28.x 最新、build-tools 优先 36.0.0）。
  - FFmpeg 源码下载强制 HTTPS（`--proto`/`--proto-redir` 均为 `=https`），使用前校验固定 sha256：`FFMPEG_SOURCE_SHA256 = 09f990289327d3ebfedf4fc15cae3f884a65dab7a5aac7bbb5b01ff83900efd9`。
  - 签名：`EMBERFALL_SIGN_PASSWORD`（必填，不回显）+ `EMBERFALL_SIGN_STORE`（默认 `~/.config/emberfall/debug-signing/emberfall-debug.p12`），缺失时用 keytool 自动生成 PKCS12（目录 0700、文件 0600）。
- `platform/android/build_movie_codec.sh`：无 `flock` 时用 python3 `fcntl.flock` 包装/`mkdir` 锁回退；自动探测 `darwin-x86_64`/`linux-x86_64` NDK prebuilt；兼容 bash 3.2（去掉 `mv -T`）。

### 1.4 Rust workspace（D8/D11/D13）
- 新增根 `Cargo.toml`（members：`nnn-sys`、`emberfall`、`emberfall-host`、`emberfall-gpu`、`emberfall-android`；`[workspace.dependencies]` 中声明并锁定 `wgpu = "=31.0.1"` + `default-features=false, features=["vulkan","gles","wgsl","std"]`，以及 Phase 6 的 `cosmic-text/swash/cpal/winit`，未使用项不进 `Cargo.lock`）、`Cargo.lock`。
- `crates/nnn-sys`：`build.rs` 用 `cmake` crate 构建 `platform/ffi`，按依赖顺序链接 9 个 C++ 静态库 + `png16` + `z`；macOS 链 `c++`，Linux 链 `stdc++`/`m`，Android 显式定位 NDK API stub 目录（API 级先于 sysroot 顶层）并静态链接 `c++_static`/`c++abi`/`unwind`（不产生 `libc++_shared.so` 依赖）。bindgen 0.73.2 为可选 build-dependency（feature `regenerate-bindings`），`src/bindings.rs` 已预生成并提交，默认构建不依赖 libclang。
- `crates/emberfall`：安全封装 `abi_version()`、`Runtime::{create, fork}` + `Drop` + `Error`；4 个测试（abi、create/fork/drop、嵌套 fork、非 UTF-8 路径拒绝）。
- `crates/emberfall-host`、`crates/emberfall-gpu`：空壳 lib。
- `crates/emberfall-android`：cdylib `libsystemnnn.so`，导出测试 JNI 跳板 `Java_com_emberfall_smoke_Smoke_nativeAbiVersion` / `nativeRuntimeProbe`（`catch_unwind` 隔离 panic，`jni 0.22.5`）。
- `.cargo/config.toml` 固化 `aarch64-linux-android` 链接参数：`-Wl,-z,max-page-size=16384`、`-Wl,--exclude-libs,ALL`、`-Wl,--no-undefined`。
- `platform/ffi/smoke/`：最小冒烟 APK（`Smoke.java` Activity + `build_smoke_apk.py`，使用 SDK 原生工具与临时 PKCS12 keystore）。

## 2. 验证证据

### 宿主（macOS arm64）
- `ctest`（`build/scene-host-debug`）：**21/21 通过**（core 15 组 + render + scene/legacy-chart/asset-panel/surface-binding/config-audit）。`emberfall-android-jvm` 未注册：本机未设置 `ANDROID_SDK_ROOT`/`ANDROID_HOME` 且作者路径已删除，找不到 android.jar（符合 Phase 0 的可复现子集策略）。
- `platform/ffi` header smoke：`ef_abi_version=1`、`ef_version_string=emberfall-c/1 phase0`、空参数返回 `EF_STATUS_INVALID_ARGUMENT`、空目录 `create`/`fork` OK。
- `cargo test --locked`：**4 passed**（macOS 链接链含 `c++` 正常）。
- `cargo deny check licenses bans sources`：通过；`cargo audit`：45 个依赖、无漏洞（首次 TLS 失败后重试成功）。

### Android 构建与产物
- FFmpeg 8.1.3 arm64 shared 本地 NDK 构建耗时 54s；5 个 `.so` 均为 ELF64 AArch64。
- 基线 APK：`build/tyranor/SystemNNN-Emberfall-0.8.1-arm64.apk`
  - 大小 7,255,704 字节；sha256 `60042aa3b5e4aab49f72211d6652cfb516efad1b1176f617bbd25a1ed7209d47`
  - badging：`com.tyranor.runtime.systemnnn.rendertrial` v0.8.1 (85)，minSdk 26 / targetSdk 35 / native-code arm64-v8a
  - 含 `lib/arm64-v8a/libsystemnnn.so` + 5 个 FFmpeg `.so` + 10 个 `assets/licenses/*`；`apksigner verify`、`zipalign -c -P 16 -v 4` 通过。
- Rust 冒烟 `.so`（`target/aarch64-linux-android/debug/libsystemnnn.so`）：
  - `llvm-nm -D --defined-only` 仅 2 个导出：`Java_com_emberfall_smoke_Smoke_nativeAbiVersion`、`Java_com_emberfall_smoke_Smoke_nativeRuntimeProbe`（无多余 C++ 符号）；
  - 4 个 PT_LOAD 对齐均为 `0x4000`；`DT_NEEDED` 仅 `libdl.so`、`libc.so`（无 `libc++_shared.so`）。
- 冒烟 APK：`build/smoke/emberfall-smoke.apk`（17,752,542 字节，debug `.so` 未裁剪）；`apksigner`/`zipalign -P 16` 通过。

### 真机验收（TB375FC / HA2DY81R，Android 16，arm64-v8a）
- 基线 APK 安装成功（设备此前未安装 `com.tyranor.runtime.systemnnn.rendertrial`）：
  - 冷启动首页正常（`build/device/baseline-home.png`）；
  - 以 `com.tyranor.runtime.extra.FOLDER_PATH=/sdcard/galgame/魔法少女消耗战线 死终Ω神盾/DeadEndAegis [zh]` 启动，经开场动画进入开场画面（`build/device/baseline-game.png`），logcat 无 FATAL。
- Rust 冒烟 APK 安装并启动 `com.emberfall.smoke/.Smoke`：
  - logcat：`I EmberfallSmoke: abi=1 probe=0`（`abi` 为 C ABI 版本，`probe=0` 表示真机上 Rust → C ABI → C++ `RuntimeContext` create/fork/free 成功）；
  - `uiautomator dump` 中 TextView `text="abi=1 probe=0"`；
  - 验收后已卸载冒烟应用；基线应用保留在设备上供后续阶段对照。

## 3. 偏离与备注
- `cargo ndk` 4.1.2 的平台参数为 `-P 26`（`-p` 被当作包名）。
- NDK r28 下必须把 API 级 stub 目录（如 `sysroot/usr/lib/aarch64-linux-android/26`）排在 sysroot 顶层三连目录之前，否则 `-ldl` 会命中 `libdl.a` 中的 LLVM 位码成员导致 ld.lld 报 `Invalid record`。
- 本机无 `docker`/`flock`，FFmpeg 走 D9 主路径（本地 NDK 编译）；`--movie-codec-linkage static` 未在本次构建验证（仅验证默认 shared）。
- Windows/WSL 原构建路径按代码分支保留，未在本机回归。
- 本地调试签名 keystore 位于 `~/.config/emberfall/debug-signing/emberfall-debug.p12`（0600，口令经 `EMBERFALL_SIGN_PASSWORD` 传入，未入库）。
- 工程记录产物：`build/device/baseline-home.png`、`baseline-game.png`、`smoke.png`、`smoke2.png`（build/ 不入库）。

## 4. 下一步（Phase 1）
按计划 §4 Phase 1 实现完整 C ABI 门面（会话生命周期/步进/推进入口/画面与平面/快照存档/音频/运行时参数/纹理资产），并补齐 Rust 安全封装与 fixtures 逐字节对拍。
