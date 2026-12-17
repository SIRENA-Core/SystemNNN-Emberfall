# Rust 胶水层 + C++ 核心 + wgpu 渲染：调研结论与实施计划（Android 优先）

- 日期：2026-12-17
- 状态：**实施完成（Phase 0–7 首版）**。逐阶段提交：`046a7a1`(P0)、`f667f3b`(P1)、`e53eb25`(P2a)、`1977fa0`(P2b)、`3915f76`(P3)、`be42161`(P4)、`9b85e69`(P5)、`7d76ce5`(P6)、`7f67498`(P7)；逐阶段记录见 [docs/phase-reports/](phase-reports/)。Phase 7 首版完成标题/系统菜单/读取存档/环境设定与桌面存档槽，鉴赏/图表/modal 等更完整 UI 仍为远期项；会话层评估结论为维持 D3（保留 C++ `GameSession`）。**Phase 8（Android 正式替代收口：真机验收矩阵 + 剩余特效族迁移）进行中，第一批已完成**：p5 真机矩阵基线走查、特效 52/9/65/61（`4f55884`）与 blur 77/125/126（`8d84f8d`）GPU 迁移、新 APK `-rust-p8` 真机同签名验证（`failures=0`、`scene_legacy` 占比 52.8%→36.2%）；剩余矩阵项与后续特效族见 [docs/phase-reports/phase-8.md](phase-reports/phase-8.md)。
- 目标：将项目改造为「Rust 胶水层调用 C++ 核心，渲染走 wgpu」，Android 优先落地，桌面宿主随后

## 0. 结论摘要

- 现状是纯 C++17 引擎 + Android Java 前端：`core/`（约 1.2 万行）、`platform/render/`（约 0.7 万行，软件合成器）、`platform/scene/`（约 1.1 万行，`GameSession` 状态机）、`platform/android/`（约 2.3 万行 Java + 2.8 千行 JNI），构建为 CMake + Python 打包，仓库内无任何 Rust/Cargo 痕迹。
- 目标架构：**C++ 保留为唯一权威引擎实现**（脚本 VM、调度器、音频混音、解码、`GameSession` 状态机、特效状态数学、快照/PC 存档格式）；**新增 C ABI 门面**供 Rust 调用；**Rust 作为胶水层与宿主**：Android 上以 Rust cdylib 产出 `libsystemnnn.so`，Java 零改动，所有 `Java_*` 导出符号由 Rust 薄跳板提供（未迁移方法由改名后的 legacy C++ JNI 实现经内部 C ABI 转发），调用 C++ 核心并通过 **wgpu 输出到 Android `Surface`**；桌面宿主（winit + cpal + Rust 文字平面）在 Android 链路稳定后实施。
- 渲染改造为渐进式：**GPU 呈现 → 消息平面与末槽合成 → 图层/转场/特效全 GPU**；现有软件渲染器 `Layers` 永久保留为参考实现（oracle）与回退路径。
- 最大技术风险有两处：① Phase 0 需在本机 macOS 上打通 Android 构建链（现有 `build_player.py` 仅支持 Windows + WSL，硬依赖 `LOCALAPPDATA` 与 `.exe` 工具；FFmpeg 构建脚本仅支持 x86-64 Linux/WSL）；② 103 个可配置特效编号（另有 17 个基础编号）、`advance()` 约 52 个编号、96 种转场、3 种混合模式迁到 WGSL 后仍须满足 `render_tests` 的逐字节断言（无容差）。对策分别为脚本参数化/容器化与「双后端差分测试 + 按能力回退软件 + WGSL 整数等价数学」。
- 已拍板决策摘要：

| 决策项 | 结论 |
|---|---|
| 平台顺序 | **Android 优先**（独立 APK / TYN，真机验收）；桌面宿主随后 |
| FFI 形式 | C ABI 门面 + `bindgen`；`cxx` 仅可选用于纯数据解码类 |
| 会话层归属 | 长期保留 C++ `GameSession`，经 C ABI 暴露，不重写 |
| wgpu 接管深度 | 渐进全合成（Presenter → 消息平面/末槽 → 图层/转场/特效）；软件后端永久保留为 oracle 与回退 |
| Android 形态 | 保留现有 Java Activity/UI 与 Java 文字平面；Rust cdylib 接管 `libsystemnnn.so` 的 JNI 符号导出；不引入 winit Android |
| 文字栈 | 桌面阶段用 `cosmic-text` + `swash` 重做文字平面；Android 阶段继续用 Java Canvas 平面并上传为 GPU 纹理 |
| 桌面首版范围 | 仅剧情回放（含文字平面），排在 Android 主链路之后 |
| 构建集成 | Cargo workspace 主导，`cmake` crate 构建 C++ 静态库；Android 用 `cargo-ndk` 产 cdylib；Phase 0 打通 macOS 主机 Android 构建；`wgpu = "=31.0.1"` 且显式固定 features（`default-features=false` + `vulkan,gles,wgsl,std`） |

## 1. 调研结论：现状与约束

### 1.1 分层与关键事实

| 层 | 规模/目标 | 关键事实 | 证据 |
|---|---|---|---|
| `core/` | 6 个静态库 | 无任何对外 C ABI，公开接口全是 C++17 命名空间 API；STL 类型（`std::string/vector/function/shared_ptr/filesystem::path/optional`）、异常、虚基类回调 `CScriptCallBack`（13 个虚方法）贯穿接口；无可变全局状态 | `core/include/nnn/script.hpp:129,195`、`core/include/nnn/scheduler.hpp:37`、`core/include/nnn/runtime_context.hpp:87`、`core/include/nnn/game_audio.hpp:75` |
| `core/` 构建 | CMake + CTest 15 组测试 | `nnn-script-core`、`nnn-image-core`、`nnn-archive-core` **未开 PIC**（独立构建 core 或经 `platform/scene/CMakeLists.txt` 聚合构建时生效；`platform/android/player/CMakeLists.txt:4` 全局 ON 时已继承），链接进 cdylib 前必须修正；内嵌 zlib 1.4、libpng 1.6.59、stb_vorbis 1.22、stb_image 2.30 | `core/CMakeLists.txt:7-13,42-47,60-63,76-119` |
| `platform/render/` | `emberfall-render` 静态库 | 软件合成器 `Layers`：32 槽位（末槽为屏幕特效）、`Surface` RGB8、纹理直通 RGBA8、消息平面/图表目标预乘 RGBA8；3 种混合（Standard/PcColorAdd/PcTranslucent）+ additive/color_key/mask；`effects.cpp`：103 个可配置编号（`known` 51 + `known_v5` 42 + `geometry` 10，`configure` 103 个 case）、24 个连续循环、`advance()` 分发约 52 个编号（状态 struct 见 `effects.hpp`），`layers.cpp` 另有 17 个基础编号；wipe 支持 0..95；overlap 带 `OverlapDecoration/OverlapCapture` 宿主回调；快照序列化图层/特效状态/once/particle 并带版本兼容开关 | `platform/render/include/emberfall/layers.hpp:17-176`、`platform/render/src/layers.cpp:591-768`、`platform/render/src/effects.cpp:1050,3572-3589`、`platform/render/src/wipes.cpp:702-757` |
| `platform/render/` 测试 | 1 组测试（1739 行） | 全部为精确字节相等断言（`require(a == b)`，`render_tests.cpp:18,42-51`），无容差；覆盖 blend、chart、wipe 0..95、几十种逐帧特效、overlap、消息平面、快照恢复 | `platform/render/tests/render_tests.cpp:18,42-51,191,853,1304` |
| `platform/scene/` | `emberfall-scene` 静态库 | `GameSession` 为 pimpl（`struct Impl; unique_ptr<Impl> data_`），`game_session.cpp` 6414 行；帧驱动状态机 `step_frame(timing, input) -> FrameState`，`Wait` 11 态；强耦合 `render::Layers`、`GameAudio`、`RuntimeContext`；推进门控（`request_advance/skip_effective/auto_ready`）在 Core 侧计算；含桌面最小宿主 `nnn-scene-player`（抓帧 PNG/JSON、音频导出、PC 存档导入导出） | `platform/scene/include/emberfall/game_session.hpp:21,28-103,129-273,371-373`、`platform/scene/src/player.cpp`、`platform/scene/README.md:3-19,33` |
| `platform/android/` Java | 约 2.3 万行、71 个 Java 源文件（`*Panel` 21 个） | `NativeGame` 157 个 `static native` 方法；`PlayerActivity`/`GameRunner`（HandlerThread worker 拥有会话与确定性输入日志）；文字平面由 Java Canvas 栅格化（含注音/强调/光标/选项）；`DeviceAudio` 在音频线程以 `NativeGame.audio` 拉取 PCM；影片由 `MoviePlayback` → `movie_jni.cpp` + FFmpeg 8.1.3 播放 | `platform/android/player/java/NativeGame.java:7-186`、`platform/android/player/player_jni.cpp:2029,1569,660,677`、`platform/android/player/java/PlayerActivity.java:37` |
| `platform/android/` native | `libsystemnnn.so` | `systemnnn` SHARED 由 `player_jni.cpp`/`ui_preview_jni.cpp`/`movie_jni.cpp` 编成，链接 `emberfall-scene android jnigraphics log` + FFmpeg 五库（`MOVIE_CODEC_ROOT`，shared/static 可选）；`--no-undefined --exclude-libs,ALL -z max-page-size=16384`；全局 `CMAKE_POSITION_INDEPENDENT_CODE ON`。JNI 符号按 `Java_com_tyranor_runtime_systemnnn_NativeGame_<name>`（另有 `NativeUiPreview`、`MoviePlayback`）直接导出，无 `RegisterNatives`；现状共导出约 168 个 `Java_*`（`NativeGame` 声明 157 个，另有 10 个额外导出如 `copyStoryFrame`/`takeScreenLayer`，`player_jni.cpp:665,1508`）；jlong 句柄即 C++ 对象地址（`reinterpret_cast<jlong>(p.release())`）；`present()` 被 `tick`/`advanceOpening`/`configureMenuBackground`/`presentSurface`/`restoreSnapshot` 调用（`player_jni.cpp:189,421,461,644,1218`）；`--exclude-libs,ALL` 会隐藏静态库内符号 | `platform/android/player/CMakeLists.txt:4,16,30-31`、`platform/android/player/player_jni.cpp:292-293,665,1508`、`platform/android/player/ui_preview_jni.cpp:219-220`、`platform/android/player/movie_jni.cpp:203` |
| `platform/android/` 画面 | 软件呈现路径 | `copy_scene_rgba` 把 RGB8 帧转 RGBA 写入 `ANativeWindow_lock` 缓冲后 `unlockAndPost`；`StoryCompositor` 合成消息平面/浮动层后 `submit`；Java 侧已按安全区等比布局并把 buffer 设为逻辑尺寸（`PlayerActivity.java:126-141,406-428`、`player_jni.cpp:198`）；`presentStoryFrame` 返回值与 `SurfaceTexture.getTimestamp()` 比较（`PlayerActivity.java:580,1316-1322`）；`createSurface` 在 UI 线程、`present` 在 worker（`GameRunner.java:1004,2055`） | `platform/android/player/player_jni.cpp:167,196-214,228-244`、`platform/scene/src/story_compositor.cpp:119-216` |
| 构建脚本 | Windows/WSL 专用 | `build_player.py` 依赖 `wsl`、`curl.exe`、`aapt2.exe`、`java.exe`、`zipalign.exe`；硬读 `LOCALAPPDATA`（`:54`）；FFmpeg 源码下载无哈希校验（`:30-37`）；签名密钥口令硬编码（`:133-141`）；从源码构建 FFmpeg 后随 APK 打包许可文本（`:81-107`） | `platform/android/build_player.py:30-77,81-107,110-143`、`platform/android/build_movie_codec.sh:1-2,20` |
| 工程约定 | 白名单 `.gitignore` | 根 `.gitignore` 用 `/*` 白名单，仅放行 `core/`、`platform/`、`assets/`、README 等；`Cargo.toml`、`Cargo.lock`、`crates/`、`.cargo/`、`docs/` 当前均被忽略 | `.gitignore:1-13` |
| 其他硬编码 | 作者机器路径 | scene 的 JVM 测试把 `/home/rooboko/.cache/...`、`/mnt/c/Users/a7188/Desktop` 作为候选路径；无本地游戏目录时 `emberfall-android-jvm` 直接失败（`:176-185`）；`nnn_config_audit.py:365` 默认 upstream 目录不存在 | `platform/scene/CMakeLists.txt:66,88,132,176-185` |

### 1.2 FFI 障碍（core）

- 几乎每个公开 API 都跨 ABI 使用 `std::string`（错误详情、`SystemEvent::text`、`GameAudio::submit` 返回值等）、`std::vector`、`std::optional`、`std::filesystem::path`。
- 回调形态重：`CScriptCallBack` 虚基类、`Reader`/`FilenameEncoder`/`VoiceLiveInputs`/`MusicStopOutput` 等 `std::function` 端口。
- 异常流：`snapshot.hpp`、`game_config.hpp`、`chart_graph.hpp`、各目录类构造即可能 `throw`；FFI 边界必须由 C++ 侧 try/catch 全包并转错误码。
- 线程规则：VM 与 `ScriptScheduler` 单线程不可重入；`RuntimeContext` 内部有 `mutex` 且 `with_parameters` 锁内回调不可重入；`GameAudio::submit` 限游戏线程、`pull` 单消费者（音频线程）；`RuntimeContext`/`GameAudio` 不可拷贝。
- 合法注入点：`resource::FilenameEncoder`（中文/CP932 资源名编码钩子）与 `SessionOptions::filename_encoder` 必须从 Rust 侧提供，否则非 ASCII 资源名查找退化。Android 现有实现经 JNI 调 Java（`platform/android/player/player_jni.cpp:308`、`resource_names_jni.hpp:12-45`、`GameResourcePaths.java:14-20`）；Rust 侧用 CP932 编码（如 encoding_rs windows-31j）时须验证不存在替换字符语义。
- 纯函数型接口（`archive::{parse_gtb,find_entry,load_index,read_member}`、`nnn::dwq::decode`、`png`/`image` 解码、`snapshot` 读写）无锁无全局，薄包装即可。

### 1.3 宿主与胶水层边界

- `GameSession` 状态机与周期步进：`step_frame` 在游戏线程完成 VM 执行、音频事件提交、图形/转场推进；`surface()/scene_surface()` 输出左上角 RGB8 软件帧（返回引用，跨 FFI 需区分借用/拷贝）；`StoryCompositor` 在 Android 上把消息平面（预乘 RGBA）与浮动层合入并提交到 `ANativeWindow`。
- 宿主侧必须提供：帧循环与节拍（`pace()`/`frame_ms`）、输入（`InputState`: 鼠标/点击/长按/choice/skip）、音频设备（音频线程 `audio().pull()`）、存读档字节 IO、消息平面栅格化（当前仅 Java 实现：`DialoguePanel`/`DialogueTextView`/`DialogueMarkup`/`DialogueLayout`）、标题/菜单/存读档/鉴赏等 UI（当前仅 Java 实现）、影片播放（ffmpeg JNI）。
- Android 现有 JNI 清单与 Java 声明对应（`NativeGame.java` 157 个 `native` 方法、`NativeUiPreview`、`MoviePlayback`；另有 10 个未被 Java 声明的额外导出），全部按 `Java_<包>_<类>_<方法>` 命名，无动态注册——这是 Phase 2「符号表不变」方案的依据。
- 结论：会话编排保留 C++ 回归风险最低（行为已对齐 PC 原版且 `scene_tests.cpp` 5117 行 + fixtures 覆盖）；Rust 重写 `game_session.cpp` 6414 行不划算，列为远期可选项。

### 1.4 环境与生态（2026-12 核实）

- 本机（macOS arm64）已装：`rustc/cargo 1.96.0`、`rustup 1.29.3`（含 `aarch64-linux-android` 等 target）、`cargo-ndk 4.1.2`、`cmake 4.3.4`、JDK 17、Android SDK（platforms 31–37.2、build-tools 36.0.0/37.0.0）/NDK 28/30。`ANDROID_SDK_ROOT`/`ANDROID_HOME`/`ANDROID_NDK_HOME`/`JAVA_HOME`/`SYSTEMNNN_NDK` 环境变量均未设置。
- `cargo search wgpu`：**wgpu 31.0.1**（MSRV 1.87；2026 年内 28→31 四个大版本，breaking 频繁；默认 features 已含 `vulkan`/`gles`/`wgsl`，计划显式固定所需 features 而非依赖默认集）；winit 0.30.13；cpal 0.18.2；cxx 1.0.206；autocxx 社区 fork 维护（google 版已停更）；`cmake` crate 0.1.58；cargo-ndk 4.1.2。
- 计划引入的 Rust 依赖许可均为宽松许可（与 GPL-2.0-only 兼容，无 copyleft 冲突）：wgpu MIT/Apache、winit Apache、cpal Apache、cosmic-text 0.19.0 MIT/Apache（MSRV 1.89）、swash 0.2.11 Apache/MIT、bindgen BSD-3、jni MIT/Apache（MSRV 1.85）、`cmake`/`cargo-ndk`/`cxx` MIT/Apache；本机 rustc 1.96 满足全部 MSRV。
- 平台支持：wgpu 在 Android 走 Vulkan（模拟器可用 GLES），从已有 Android Activity 集成需经 `Surface`/`ANativeWindow`（参考 `jinleili/wgpu-in-app`）；macOS 走 Metal。

## 2. 目标架构

### 2.1 总览

```
┌──────────────── Android（Java 保留，零改动）────────────────┐   ┌── 桌面（Phase 6，后续）──┐
│ PlayerActivity・GameRunner・71 个 Java 源文件・Canvas 文字平面│   │ emberfall-desktop (winit)│
│                │ JNI（Java_com_tyranor_..._* 符号表不变）     │   │ emberfall-text (Rust)    │
└────────────────┼───────────────────────────────────────────┘   │ emberfall-audio (cpal)   │
                 ▼                                               └────────────┬─────────────┘
┌────────────────────────────────────────────────────────────────────────────▼─────────────┐
│ emberfall-android (Phase 2, Rust cdylib = libsystemnnn.so, cargo-ndk)                     │
│   ├─ JNI 导出：全部 Java_* 由 Rust 薄跳板导出；未迁移方法转发到 legacy C++ 内部实现           │
│   ├─ emberfall-host：帧循环/输入/存档 IO                                                   │
│   ├─ emberfall-gpu (wgpu)：Presenter → 消息平面+末槽合成 → 图层/转场/特效后端                 │
│   └─ emberfall (safe API) → nnn-sys (bindgen) ──► platform/ffi/emberfall_c.h (C ABI)      │
└──────────────────────────────────────────────┬────────────────────────────────────────────┘
                                               ▼
┌──────────────────────────── C++ 核心（保留，权威）────────────────────────────────────────┐
│ platform/scene: GameSession 状态机（VM 步进/快照/PC 存档/装饰会话/模态）                      │
│ core/: CExecScript・ScriptScheduler・RuntimeContext・GameAudio・DWQ/PNG/GTB/GPK 解码         │
│ platform/render/: 软件 Layers（永久保留为 oracle 与回退）+ RenderBackend 接缝                │
└───────────────────────────────────────────────────────────────────────────────────────────┘
```

### 2.2 Cargo workspace 划分（新增）

```
Cargo.toml                       # [workspace]
crates/
  nnn-sys/                       # bindgen 绑定 + build.rs（cmake crate 构建并链接 C++ 静态库，含 legacy JNI 静态库）
  emberfall/                     # 安全 Rust API：Session/Audio/Runtime/Texture/FrameState DTO
  emberfall-host/                # 帧循环、pace、输入映射、存档字节 IO、RuntimeContext 生命周期
  emberfall-gpu/                 # wgpu：Presenter（Phase 2）→ 消息平面/末槽合成（Phase 3）→ 全合成后端（Phase 4），WGSL 全部收敛于此
  emberfall-android/             # Phase 2：cdylib（cargo-ndk），导出 Java_com_tyranor_runtime_systemnnn_* JNI 符号（薄跳板）
  emberfall-audio/               # Phase 6（桌面）：cpal 输出流，回调内 pull GameAudio::pull
  emberfall-text/                # Phase 6（桌面）：文字平面（cosmic-text + swash；注音/强调/nextX/姓名/光标/选项）
  emberfall-desktop/             # Phase 6（桌面）：winit 可执行程序（仅剧情回放）
platform/ffi/                    # 新增 C ABI 门面：emberfall_c.h + emberfall_c.cpp + CMakeLists.txt
                                 # （add_subdirectory core/render/scene，BUILD_TESTING=OFF，产出 emberfall-ffi 静态库）
```

### 2.3 C ABI 门面设计要点（`platform/ffi/`）

- 纯 C 头文件 `emberfall_c.h`，不暴露任何 STL/模板/异常：
  - 版本与布局校验：`ef_abi_version()` + 各 DTO `struct_size` 字段；C 头与 Rust 绑定两侧用 `sizeof/offsetof` 静态断言核对布局。
  - 不透明句柄：`ef_runtime*`、`ef_session*`、`ef_audio*`、`ef_texture*`、`ef_chart*`；
  - POD DTO + 明确所有权：`ef_bytes{const uint8_t* data; size_t len;}` 由调用方经 `ef_free_*` 释放；出参结构体字段定长/调用方缓冲；
  - 错误模型：所有 `extern "C"` 函数 `try/catch(...)` 全包，返回 `ef_status` 错误码 + 线程局部错误消息；Rust 导出侧（JNI/回调）用 `catch_unwind` 隔离 panic，禁止 panic 跨 FFI；
  - 回调：Rust 传给 C++ 的仅限 C 函数指针表（`filename_encoder`、`local_clock`、`script_debug_output`、日志）；`step_frame` 的 `OverlapCapture` 作为独立参数回调；回调内**禁止重入**（对应 `RuntimeContext::with_parameters` 锁内回调约束），C++ 侧编写 `CScriptCallBack`/`std::function` 适配器，Rust 不继承 C++ 类；
  - 线程契约写进头文件注释：session 操作仅游戏线程；`ef_audio_pull` 仅音频线程；`RuntimeContext` 句柄可跨会话共享（`retain/fork` 引用计数）。
- 关键函数组（按 Android 剧情路径优先）：

| 组 | 代表接口 | 对应 C++ |
|---|---|---|
| 会话生命周期 | `ef_runtime_create/fork/destroy`、`ef_session_open/open_with_runtime/open_replay/destroy`（含 `SessionOptions::queue_audio_events` 选项） | `RuntimeContext`、`GameSession` 构造/`create_ui_preview` |
| 步进与状态 | `ef_session_step(timing, input) -> ef_frame_state`、`ef_session_pace/frame_ms/state`、`ef_session_take_audio_events` | `step_frame`/`FrameState`/`InputState` |
| 推进入口 | `ef_session_request_advance/auto_ready/skip_effective/text_characters/visible_text/...` | 同名方法 |
| 画面与平面 | `ef_session_surface/scene_surface`（区分借用/拷贝）、`ef_session_set_message_plane/clear/needs/expected_key/after_present/layers_capture...` | `surface()`、`set_message_plane`、`PlaneKey`、`ScreenLayerFrame` |
| 快照与存档 | `ef_session_snapshot`、`restore_snapshot(verify 回调 + keep_music_position/migrate_legacy_system_variables/restart_music)`、`inspect_snapshot`（字节版，C++ 侧为 `snapshot::Reader&`）、`restore_pc_save/load_pc_save_candidate/export_presented_pc_save/inspect_pc_save` | 同名方法 |
| 音频 | `ef_audio_pull(handle, int16_t*, frames)`、音量/角色/系统语音设置子集、`ef_audio_save/load_snapshot` | `GameAudio` |
| 运行时参数 | `ef_runtime_set_parameter/update/snapshot_parameters` | `RuntimeContext` |
| 纹理/资产 | `ef_texture_load(session, name)`（返回 canvas/边距/RGBA8）、`ef_texture_release` | `GameAssets` + `dwq::decode` |
| 模态/图表/地点（UI 期） | `ef_session_modal_*/chart_*(ChartView 句柄)/places_*/status_*` | `ScriptModal`、`shared_ptr<ChartView>`、`places()/place_mode()` 地点与角色 DTO |
| 渲染后端接缝（Phase 4） | `ef_render_*` 函数/vtable（见 4a） | `emberfall::render::RenderBackend` |

### 2.4 JNI 符号表与旧实现共存（Phase 2 关键机制）

- 线上 `System.loadLibrary("systemnnn")`（`NativeGame.java:8`）只加载一个库；最终 `libsystemnnn.so` 由 Rust cdylib 产出（`cargo-ndk`），C++ 静态库（core/render/scene/ffi + 现有 JNI 源码）全部链接进去。
- **符号表不变，全部由 Rust 薄跳板导出**：`Java_com_tyranor_runtime_systemnnn_NativeGame_<name>`、`..._NativeUiPreview_<name>`、`..._MoviePlayback_<name>`。原因是 `--exclude-libs,ALL`（`player/CMakeLists.txt:31`）会把静态库内定义的符号隐藏，rustc cdylib 默认也只导出 Rust 的 `#[no_mangle]` 符号；`--whole-archive` 只保证目标文件被纳入链接，不恢复可见性。
- **增量迁移**：
  - legacy C++ JNI 实现编译期统一改名/内部化（如 `ef_legacy_*`，经薄 C ABI 暴露，签名仍是 JNI 的 `JNIEnv*/jobject/...` 原始指针），由 Rust 侧 `#[no_mangle] extern "system"` 跳板导出并转发；备选是仅对选定符号使用自定义导出清单/version script。
  - 导出者唯一：所有 `Java_*` 符号的导出者都是 Rust 跳板；未迁移方法由跳板转发 legacy 内部符号，迁移后跳板改为直接实现并移除 legacy 侧对应内部符号，杜绝重复定义。
  - **呈现相关 JNI 必须整组迁移**：`createSurface/releaseSurface/deactivateSurface/bindSurface/presentSurface/presentStoryFrame`，以及内部会触发 `present()` 的 `tick/tickStory/advanceOpening/configureMenuBackground/restoreSnapshot` 等（`player_jni.cpp:189,421,461,644,1218`）；否则 legacy 的标题/开场/菜单背景路径取不到新的 Rust surface。
  - jlong 句柄当前就是 C++ 对象地址（`reinterpret_cast<jlong>(p.release())`）：句柄只有唯一 owner 一侧（迁移按方法整组切换，同一时刻只归一侧）；legacy 实现与 Rust 实现不共享同一套 C++ 对象内部结构，只通过句柄 token 经 C ABI 访问。
- 链接约束（与现有 `systemnnn` 对齐）：`c++_static`、`-Wl,--no-undefined`、`-Wl,--exclude-libs,ALL`、`-Wl,-z,max-page-size=16384`（`platform/android/player/CMakeLists.txt:30-31`）；增加 `--gc-sections`、version script 仅导出 `Java_*` 与 C ABI 符号、`llvm-strip` 收敛符号面。
- 导出契约测试：解析 `NativeGame.java`/`NativeUiPreview.java`/`MoviePlayback.java` 的 `native` 声明与 `llvm-nm -D --defined-only libsystemnnn.so` 对比，判据为「Java 声明 ⊆ 导出集合」+ 显式白名单（现状 C++ 导出约 168 个、`NativeGame` 声明 157 个，多出的约 10 个如 `copyStoryFrame`/`takeScreenLayer`，`player_jni.cpp:665,1508`，须登记）；无缺无重。

### 2.5 职责边界

| 归属 | 内容 |
|---|---|
| C++ 保留（权威） | 脚本解密/校验/VM/调度器；`RuntimeContext`；`GameAudio`（解码/混音/序列化）；图像/归档解码；`GameSession` 全部状态机与快照/PC 存档格式；特效/转场的状态推进与参数计算（`effects.cpp` 的 `advance`、确定性 xorshift、easing）；占时保留的 legacy JNI（ui_preview/movie/未迁移面板入口） |
| C++ 新增 | `platform/ffi` C ABI 门面与回调适配器；`RenderBackend` 抽象接口及软件实现包装（复用现有 `Layers`）；legacy JNI 改名/内部化与符号清单测试；PIC 等构建修正 |
| Rust 新增（胶水层） | Android：`libsystemnnn.so`（cdylib + JNI 薄跳板导出）、wgpu Presenter/Compositor/Effects、帧循环/输入/存档字节 IO（文件落盘由 Java 负责）、消息平面纹理上传；桌面（Phase 6）：winit、cpal、`emberfall-text` 文字平面、存档文件 IO |
| wgpu 接管（渐进） | Phase 2 仅整帧上传+1:1 呈现到 Android Surface；Phase 3 消息平面预乘 over + 末槽（+floating）合成；Phase 4 图层/混合/矩形/wipe/特效；读回（缩略图/GET/截屏层/快照）走 RTT + buffer readback |
| 不变更 | 游戏目录结构、`spt` 脚本格式；PC 存档与全局进度文件（`dataN.sav`/`sysfile*.sav`/`tsysfile*`/`result.sav`/`MINICG`、`emberfall-system.cfg` v4、`emberfall.chart/`、`emberfall.read/.ext/.gallery`、`emberfall.last-slot`）与快照 v1–18 的读取兼容与输出字节不变；Android Java UI 与文字平面；TYN 接入（`SystemNnnHost`/`package_tyn.py`，按 Phase 5 更新其清单） |

## 3. 已拍板决策记录

| # | 决策项 | 结论 | 理由 / 影响 |
|---|---|---|---|
| D1 | 目标平台顺序 | **Android 优先**；桌面宿主排在 Android 主链路稳定之后 | 用户面在 Android；真机（已连接联想平板 TB375FC，adb 管 `/sdcard/galgame`）可直接验收；代价是 Phase 0 需先打通 macOS 上的 Android 构建链 |
| D2 | FFI 形式 | **手写 C ABI 门面 + `bindgen`**；`cxx` 仅可选用于 `archive`/`dwq` 解码等纯数据接口 | 现有 API 的虚接口/`std::function`/异常/`filesystem` 无论如何都需要 C++ 侧适配器；纯 C 头对 Android NDK 交叉编译最省心；不引入已停更的 autocxx |
| D3 | 会话层归属 | **长期保留 C++ `GameSession`**，经 C ABI 暴露；不重写 | `game_session.cpp` 6414 行、已对齐 PC 原版且回归网完整（`scene_tests.cpp` 5117 行 + fixtures）；重写风险与工作量数倍 |
| D4 | wgpu 接管深度 | **渐进全合成**：Presenter → 消息平面/末槽 → 图层/转场/特效；**软件后端永久保留**为 oracle 与回退，不删除 | 现有 `render_tests` 逐字节断言、特效/转场体量大；双后端差分 + 按能力回退保证随时可回归 |
| D5 | Android 形态 | **保留 Java Activity/UI/文字平面**；Rust cdylib 接管 `libsystemnnn.so`（全部 `Java_*` 由 Rust 薄跳板导出）；wgpu 输出到 Android `Surface`；不引入 winit Android（Phase 0 冒烟失败时按 D11 回退 staticlib 方案） | Java 面约 2.3 万行、71 个文件，零改动接入；`winit 0.31` 仍在 beta，`android-game-activity` 风险大 |
| D6 | 文字排版栈 | 桌面阶段采用 **`cosmic-text` + `swash`**（整形/排版/栅格化），以 Java 实现与测试向量为基准；Android 阶段不重做文字（继续 Java Canvas 平面 → GPU 纹理） | 现成 crate 覆盖整形与字体回退；Android 侧零改动 |
| D7 | 桌面首版范围 | **仅剧情回放**（含文字平面与音频），不含标题/菜单/存读档/鉴赏 | 控制范围；菜单类 UI 用 modal/chart/地点 DTO 的 C ABI 后续另排期 |
| D8 | 构建集成 | Cargo workspace 主导；`nnn-sys/build.rs` 用 `cmake` crate 构建 C++ 静态库；Android 用 `cargo-ndk` 产 cdylib；`wgpu = "=31.0.1"` 且 `default-features=false` + 显式 `vulkan,gles,wgsl,std`；提交 `Cargo.lock`，构建 `--locked` | wgpu 2026 年内 28→31 四个 breaking 大版本；wgpu 依赖收敛到 `emberfall-gpu` 单 crate 便于升级隔离 |
| D9 | FFmpeg macOS 构建 | 主路径：本地 macOS + NDK 直接交叉编译 FFmpeg（改造 `build_movie_codec.sh`：可移植锁替代 `flock` 硬依赖、按宿主选择 NDK `prebuilt/<host>`、必要时以 Rosetta 运行 darwin 工具链）；失败才回退 Linux 容器/已有缓存产物 | 不把容器作为主路径依赖；与 Phase 0 跨平台打包同一工作流 |
| D10 | legacy JNI 处置与存档边界 | `ui_preview_jni`/`movie_jni`、面板类入口与存档相关 JNI（`saveLayoutConfig`/`setChartStorage`/`readState`/`galleryState` 等）**永久保留 legacy C++ 转发**，只迁移故事主链路/呈现/输入/高频快照路径；Android 端文件落盘仍由 Java 负责（`GameRunner.java:2494-2495`），Rust/native 只产出与消费字节；桌面端文件 IO 由 `emberfall-host` 负责 | Java 面板不迁、FFmpeg 留 C++，迁移收益低风险高；Scoped/SAF 权限已在 Java 处理 |
| D11 | Phase 2 迁移形态 | 目标形态为「Rust cdylib + 全量 `Java_*` 薄跳板」；Phase 0 冒烟作为 go/no-go 闸门：若 rustc 链接/符号导出/16KB 页等不可行，则回退备选「Rust staticlib 链入现有 C++ `systemnnn` SHARED（C++ JNI 保留，wgpu 作为 C ABI 后端）」，JNI 迁移后延 | 一次成型避免二次切换；保留可退路径 |
| D12 | 真机与性能基线 | 主验收设备为已连接联想平板 TB375FC 真机，Android 模拟器仅作最低 API 26 + GLES 回退冒烟；性能以同设备 0.8.1 基线 APK 为参照，呈现/合成/帧间隔不得劣于基线（超出测量噪声须解释或回退），测量脚本与数值入库 | 仓库现无基线流程，先建立同设备对照 |
| D13 | bindgen 与工具链依赖 | 用本机 Xcode/CLT 的 libclang 在 Phase 0 跑通 bindgen；同时在 `crates/nnn-sys/src/bindings.rs` 预生成并提交绑定（仅 C 头变更时以显式开关重新生成），构建机不强制依赖 libclang；`cargo-deny` 在 Phase 0 接入并在每 Phase 运行 | 交叉编译环境不引入 libclang；`cargo-deny` 复核许可/MSRV |
| D14 | `effect_state` 与混合后端一致性 | 权威状态（`effect_state`/`once_drawn`/粒子状态）始终留在 C++，不从 GPU 回读；同一槽/效果在同一帧只由单一后端绘制（按操作能力路由，不做逐像素混合）；粒子状态由 C++ `advance` 计算后整块定长缓冲上传，GPU 只按状态绘制；快照像素归属＝CPU 影子为源、GPU 纹理为渲染缓存，需要时回读/上传；wire format 在 Phase 4a 冻结 | 避免混合后端帧不一致与状态双源 |

实施中需实测确认的节点见 §7。

## 4. 分阶段实施计划（Android 优先）

> 每个 Phase 结束都必须：现有 C++ ctest 中不依赖作者本地路径/游戏目录的子集全绿（`emberfall-android-jvm` 用 `SYSTEMNNN_GAME_ROOT` 提供游戏目录样本或按 Phase 0 策略跳过；`nnn_config_audit.py:365` 默认 upstream 不存在，归可选检查）；新增 Rust 侧测试通过；不改动已发布的存档/脚本兼容行为；Android 阶段以真机验收为主（模拟器仅在无真机时备选）。

### Phase 0 — 构建基线、仓库治理与 macOS→Android 工具链打通（不改行为）

- 任务：
  1. 修正 `nnn-script-core`/`nnn-image-core`/`nnn-archive-core` 的 PIC（或聚合工程统一 `CMAKE_POSITION_INDEPENDENT_CODE ON`）；新增 `platform/ffi/CMakeLists.txt` 聚合 core+render+scene+门面（`BUILD_TESTING=OFF` 可配）。
  2. 调整根 `.gitignore` 白名单（现 `/*` 规则）：放行 `Cargo.toml`、`Cargo.lock`、`crates/`、`.cargo/`、`docs/`（及 `rust-toolchain.toml`）；提交 `Cargo.lock`，构建使用 `--locked`；在 `README.md` 增补方案文档链接并保持 GPL 署名一致。
  3. **Android 构建跨平台化**：参数化 `build_player.py` 的 `LOCALAPPDATA` 硬依赖（`:54`）、WSL/NDK 假设（`:62-77`）与 `.exe` 工具（`:110-143`）为 macOS/Linux 原生路径，保留原 Windows/WSL 行为；FFmpeg 8.1.3 arm64 构建落地（按 D9：macOS NDK 适配 `build_movie_codec.sh` 为主，失败才回退容器/缓存产物），下载增加固定 sha256 校验与 `--proto '=https'`（当前 `:30-37` 无校验）；先产出**现有 C++ 实现的基线 APK** 并真机启动。
  4. 新建 Cargo workspace 与空壳 crates（`nnn-sys` 带 cmake `build.rs`、`emberfall`、`emberfall-host`、`emberfall-gpu`、`emberfall-android`）；写 `platform/ffi/emberfall_c.h` 骨架（`ef_abi_version()`、句柄前向声明、`ef_status`、`ef_bytes`、allocator 约定、回调签名与不可重入注释、`sizeof/offsetof` 断言模板）。
  5. 交叉编译冒烟：`cargo-ndk` 产出 arm64-v8a 形态的 Rust cdylib，链接至少一个 C++ 静态库（含 C++ 异常与 `c++_static`）；实测 rustc 链接下 `--no-undefined`、16KB 页对齐、`--exclude-libs` 与符号可见性（Rust 薄跳板导出测试 `Java_*` 符号并在真机 `System.loadLibrary` 成功；`llvm-nm -D` 验证 legacy 静态库符号的导出方案）；把链接参数固化进 `.cargo/config.toml`/build.rs；该冒烟同时作为 D11 的 go/no-go 闸门。
  6. 仓库治理：接入 `cargo-deny`（license/advisories/sources）、`cargo-audit`、`rust-toolchain.toml`；参数化 `platform/scene/CMakeLists.txt:66,88,132` 的作者路径；记录 macOS 可复现 ctest 子集基线；签名密钥口令从硬编码（`build_player.py:133-141`）改为 0600 权限 + 环境变量。
- 验收：本机 macOS 产出可安装基线 APK 并真机启动；Rust cdylib 冒烟在真机加载成功且 `llvm-nm -D` 导出符合预期；`cargo test --locked` 有 `ef_abi_version/ef_runtime` 冒烟；原 ctest 可复现子集全绿并记录。

### Phase 1 — C ABI 门面（core + scene，按 Android 剧情路径优先）

- 任务：
  1. 实现 2.3 表中「会话生命周期/步进与状态/推进入口/画面与平面/快照与存档/音频/运行时参数/纹理资产」各组：`SessionOptions` 的 `std::function`（`filename_encoder`、`local_clock`、`script_debug_output`）与 `step_frame` 的 `OverlapCapture` 回调转为 C 函数指针表；暴露 `queue_audio_events`（Android `open` 设 `false`，`player_jni.cpp:307`；默认 `true`）；`inspect_snapshot` 提供字节版输入；`restore_snapshot` 的 `verify` 回调与 `keep_music_position/migrate_legacy_system_variables/restart_music` 三布尔透传；`FrameState.modal.chart`（`shared_ptr<ChartView>`）句柄化为 `ef_chart*`；地点/角色以 DTO 暴露；像素访问区分借用与拷贝（`surface()` 返回引用，跨 FFI 默认拷贝，零拷贝场景用借出句柄+版本号）。
  2. 安全边界：所有导函数 catch-all 转 `ef_status`；出参字符串/向量经统一 `ef_free` 释放；`ef_abi_version()` + DTO `struct_size` 校验；C 头与 Rust 绑定两侧 `sizeof/offsetof` 静态断言；Rust 导出侧 `catch_unwind`；头文件写明线程契约与回调不可重入。
  3. `nnn-sys`（bindgen）+ `emberfall` 安全包装（`Session`、`Runtime`、`FrameState`、`InputState`、`Audio`、`Chart`）；Rust 侧 `Send/Sync` 审慎标注。
  4. 回调注入：`FilenameEncoder` 用 Rust UTF-8→CP932 映射（如 encoding_rs windows-31j，验证无替换字符语义），替代现有经 JNI 调 Java 的实现（`resource_names_jni.hpp:12-45`、`GameResourcePaths.java:14-20`、`player_jni.cpp:308`）。
- 验收：
  - Rust 集成测试用 `platform/scene/tests/fixtures`（或本地游戏目录）驱动会话若干帧，与 `nnn-scene-player` 抓帧 PNG/JSON **逐字节一致**；
  - 快照 `snapshot()/restore_snapshot()` 往返字节一致，且能读取旧版快照 v1–18（`game_session.cpp:50,4972,5075-5240`、`save_layout.cpp:16`）；
  - 存档兼容回归：旧档/`sysfile*`/`emberfall-system.cfg` v4/`emberfall.chart/`/`emberfall.read/.ext/.gallery`/`emberfall.last-slot`/`result.sav`/`MINICG` 输入读取与字节输出不变（`GameSavePaths.java:18`、`SaveSlots.java:12`、`PcSystemSave.java:88`、`pc_save.cpp:430` 等）；
  - 原 ctest 可复现子集全绿；C 头编译/契约测试（`header_compile` 风格）。

### Phase 2 — Rust cdylib 接管 `libsystemnnn.so` + wgpu Presenter（真机闭环）

- 任务：
  1. `emberfall-android`：Rust cdylib 产出 `libsystemnnn.so`，链接 `emberfall-ffi` + 各 C++ 静态库 + legacy JNI 静态库；按 2.4 规则实现全部 `Java_*` 的 Rust 薄跳板导出，legacy C++ 实现改名/内部化经薄 C ABI 调用（备选：自定义导出清单仅导出选定符号）；`--gc-sections`、version script、`llvm-strip`。
     - 先迁移呈现相关整组：`createSurface/releaseSurface/deactivateSurface/bindSurface/presentSurface/presentStoryFrame` 以及内部调用 `present()` 的 `tick/tickStory/advanceOpening/configureMenuBackground/restoreSnapshot` 等；其余（`open/close/snapshot/restore/audio/...` 等故事主链路高频方法）按批次迁移；`ui_preview`/`movie`/面板类与存档相关 JNI 按 D10 永久保留 legacy 转发。
  2. `emberfall-gpu` Presenter：Android `Surface` → `ANativeWindow` → wgpu Surface；Java 侧已按安全区等比布局并把 buffer 设为逻辑尺寸（`PlayerActivity.java:126-141,406-428`、`player_jni.cpp:198`），Presenter **不做二次缩放/居中**，逻辑尺寸纹理 1:1 呈现：`Unorm` 直通（上传时仅补 `alpha=255`，不做 sRGB 二次 gamma）；`presentStoryFrame` 返回值与 `SurfaceTexture.getTimestamp()` 比较（`PlayerActivity.java:580,1316-1322`），须在提交前取 monotonic 时间戳；`createSurface` 在 UI 线程、`present` 在 worker（`GameRunner.java:1004,2055`），需明确 wgpu Surface/Device 的创建线程与呈现线程及跨线程规则（如 worker 上创建 Device，首次 bind 时以 surface handle 配置；或统一在 worker 创建）。
  3. `emberfall-host`（Android 最小版）：帧循环与节拍（`pace()`/`frame_ms`）、输入/回放参数透传、存档字节 IO；音频继续由 Java `DeviceAudio` 音频线程经 JNI 拉取 `GameAudio::pull`（经 Rust 转发或直接绑定）；保留 Java 前后台暂停/恢复与影片交接语义。
  4. 替代 `ANativeWindow_lock`/`copy_scene_rgba`/`unlockAndPost` 故事呈现路径（`player_jni.cpp:167-255`）；软件 `Layers` 合成与消息平面混合仍由 C++ 完成。
- 验收：
  - 真机运行开场/剧情若干分钟，截图与 0.8.1 基线一致（采集/比对方法见 §5）；
  - `libsystemnnn.so` 由 Rust 产出且 Java 零改动；`llvm-nm -D` 满足「Java `native` 声明 ⊆ 导出集合」+ 白名单（现状约 168 导出 vs 157 声明，多 10 个见 2.4）；同一符号无重复定义；
  - `--no-undefined`、16KB 页对齐、`zipalign -P 16 -c 4`（`build_player.py:132,143`）校验通过；
  - 呈现耗时/帧率与基线对比有数值记录（方法见 §5）；真机 Vulkan 正常，模拟器 GLES 回退（显式 `gles` feature）可用；
  - `MovieContinuationTest`（即提交 78083a6 的日常检查，`platform/scene/CMakeLists.txt:158`）与影片/面板/存读档 legacy 路径回归通过；同签名覆盖升级通过（`README.md:17`、`BUILDING.md:17`、`build_player.py:133-141`）。

### Phase 3 — Android GPU 合成：消息平面 + 末槽（+ floating）

- 任务：
  1. Java 文字平面 Bitmap → GPU 纹理上传（经现有 `pushStoryPlanes` 数据通道或直接 JNI 像素/bitmap 路径）；保留并执行 plane 契约：`expected_plane_key` 匹配、`after_present` 确认（延迟平面不得因超时授权推进；present-only 重试不记为脚本输入）、`needs_message_plane`；C ABI 需保持平面对象身份（`layers.cpp:675` 按指针判断变更）——以句柄代次/键去重，避免每帧新建导致重合成。
  2. WGSL 实现预乘 over 消息平面 + 槽 N-1（屏幕特效层）合成、`ScreenLayerFrame` 等价路径；明确 `set_message_plane` 内部构造的 LPrintBG/长图 backdrop（`game_session.cpp:6050-6065`、`layers.cpp:723-724`）与 `draw_screen_slot`/`hidden_` 条件（`layers.cpp:705,732`）的归属与条件合成；`ScreenLayerFrame` 不含 floating 与动画纹理（`layers.hpp:74-99`），需单独处理动画纹理缓存与浮动层上屏：`floating_rgba`（CTaihi）只在展示前上屏、不进 `output_`/存档/GET 抓取；
  3. 读回路径：缩略图/PC 存档 `MINICG`/`EFFECT_GET` 抓取/`commit_screen_capture` 走 RTT + `copy_texture_to_buffer`；消除整帧 CPU blend 与 `ANativeWindow_lock` 软拷贝。
- 验收：截图/缩略图/存盘图与现版逐字节一致（偏离项登记）；平面延迟/推进交互语义不变；旧存档/快照读取路径的像素输出一致；真机帧耗时对比基线与 `MovieContinuationTest` 必跑通过；存读档/回看回归通过。

### Phase 4 — 图层/转场/特效 wgpu 合成后端（RenderBackend 接缝）

- 4a（接缝）：在 `platform/render` 引入 `RenderBackend` 抽象，镜像 `Layers` 公共操作：`bind/rectangle/effect/advance/restore_layer/prepare_overlap/start_overlap/finish_overlap/resume_overlap_scene/overlap_*`、`surface/scene_surface/composed_scene/message_plane/set_message_plane/clear_message_plane`、`capture_screen_layer/commit_screen_capture/saved_screen`、`chart_layer_mask/chart_needs_composite/draw_chart_layers/draw_chart_composite`、`animation_textures/set_speaking/set_animation_off/hide_layers/after_present/presented_surface`、`save_snapshot/load_snapshot/inspect_snapshot`、`needs_redraw/composition_revision/duration/destination/save_parameters` 等。软件实现直接包现有 `Layers`；GPU 实现为薄代理，经 C vtable 调 Rust `emberfall-gpu`。**状态机、特效 `advance` 数学、确定性 seed 仍留在 C++**；按操作能力协商，未移植项回退软件路径。注意 `effects::draw` 没有独立绘制入口且直接读写 `Surface`，并依赖其它槽/saved/动画纹理/`FragmentMesh`（`effects.cpp:4222` 起、`effects.cpp:487-505`、`layers.cpp:472-484`、`game_session.cpp:3737-3738`），需定义参数化绘制协议与粒子状态每帧上传协议；混合后端下 `once_drawn` 在绘制期改写（`layers.cpp:713-718`）的帧一致性约束需明确。
- 4b（图层/转场）：纹理池与 32 槽绑定；Standard/PcColorAdd/PcTranslucent + mask/color_key/additive/rect/tint 的整数等价 WGSL（`+50/100`、`>>8`、`/255+127`、`Source32Mmx` 与 `PcColorAdd` 差异等）；overlap ping-pong（`saved_`/`previous_`/`target_` 离屏纹理）；wipe 0..95（几何决策留 C++ 或按类型下放，随机种子可重现）；`EFFECT_GET`(73)/`BUFFER`(66)/`MAE`(1) 等保留画面语义。
- 4c（特效家族）：按家族迁移 `effects.cpp` draw：整屏着色类、几何/重采样类（无法整数化的重采样以差分结果定容差并登记）、有状态/粒子类（`advance()` 覆盖约 52 个编号，状态推进仍在 C++，仅绘制下放 WGSL）、自读目标类（relief/raster/kagerou/water/melt 等需 RTT ping-pong）；每族以软件 `Layers` 为 oracle 做差分测试。
- 4d（快照兼容，修正口径）：快照格式与像素内容不变——快照确实写入 `output_/previous_/target_/saved_` 像素并在读档时直接还原（`layers.cpp:1086-1100,1140-1180`），**不能假设「GPU 纹理仅缓存、按参数重建」**。保持 C++ 序列化为准：保存时由 CPU 影子或 GPU 回读生成与现版逐字节一致的像素块，读档时还原像素或重建 GPU 纹理；`after_present`（`layers.cpp:1197-1200`）与 `commit_screen_capture`（`layers.cpp:935-942`）路径仍需回读。混合后端期间允许整帧回读/上传，随逐族迁移逐步收敛，不再宣称「消除整帧 CPU 合成」一步到位。
- 验收：`render_tests` 直接测软件 `Layers` 且为 `require(a==b)` 精确断言，不能原样跑 GPU 后端——新增双后端差分测试框架（同一场景脚本驱动软件/GPU 后端，headless offscreen + readback 对比）；`render_tests` 全部场景在 GPU 后端通过或登记为「按容差通过/已回退软件」并有清单；差分框架纳入 `cargo test`；真机帧耗时对比基线记录（§5 方法）；回退覆盖率 100%。

### Phase 5 — Android 全功能收口

- 任务：
  1. legacy JNI 收口（按 D10）：`ui_preview_jni`/`movie_jni`（保留 C++ FFmpeg 通路）、面板类入口与存档相关 JNI（`saveLayoutConfig`/`setChartStorage`/`readState`/`galleryState` 等，`NativeGame.java:40-41,75,104,160-173`）永久保留 legacy 转发；核对输出字节不变。
  2. `package_tyn.py` 适配：`PUBLIC_ROOTS`（`:21-22`）纳入 `Cargo.toml`/`Cargo.lock`/`crates/`/`.cargo/`/`docs/`；`export_apk` 的 `lib/` 仍须精确为 `libsystemnnn.so` + 五个 FFmpeg 库且 ELF 为 AArch64（`:46-54`）；复用 `check_java`（`:104-118`）；参数化 `LOCALAPPDATA`/`build-tools/36.0.0`（`:183-188`）；`SystemNnnHost`/TYN 内置接入与新 cdylib 兼容性核对。
  3. 许可与文档：按 Cargo 元数据生成 Rust 依赖许可清单并写入 APK `assets/licenses`（`build_player.py:81-107` 现为硬编码）与 `THIRD_PARTY_NOTICES.md`（含 Apache NOTICE）；同步更新 `platform/android/BUILDING.md`、`platform/android/tyn/README.md`、`README.md:11` 与 `build_player.py:89-93` 署名/来源说明；明确「新链路验收前保留 Windows/WSL 发布链（build_player + package_tyn）」。
  4. 全功能真机回归矩阵：标题/Logo/Opening、设置、存读档、鉴赏（CG/回想/音乐/影片）、流程图、小游戏、背包/商店、回看/跳转、影片播放与 `codecerror` 分支、Android 旧输入日志回放（`GameRunner.java:35,946-957`）、最低 API 26 多设备、同签名覆盖升级。
- 验收：对照 0.8.1 行为逐项通过并留有记录；打包脚本可从 macOS 主机复现 APK 与许可资产。

### Phase 6 — 桌面宿主（winit + cpal + emberfall-text，仅剧情回放）

- 任务：`emberfall-desktop`（winit 0.30 + wgpu 31，复用 `nnn-sys`/`emberfall`/`emberfall-host`/`emberfall-gpu`）；`emberfall-audio`（cpal 输出流回调内 `GameAudio::pull`，采样率取设备率）；`emberfall-text`（cosmic-text 0.19 + swash 0.2 重做文字平面：原始字节解码、`nextX` 偏移、注音/强调、姓名窗、光标帧、选项/限时条、预乘 RGBA8 与 floating 层，按 plane 契约提交）；`SessionOptions::filename_encoder`/`local_clock` 由 Rust 提供；存档文件 IO 由 `emberfall-host` 负责（D10）；固定 `cosmic-text`/`swash`/`jni` 版本。
- 验收：macOS 桌面窗口完整剧情回放（对白可见、音频连续）；截图对比 Android/`nnn-scene-player`；PCM 与 `nnn-scene-player --wav` 前 N 秒一致；输入日志回放通过；Linux/Windows 构建通过。

### Phase 7（可选/远期）— 桌面菜单/存读档/鉴赏 UI；是否最终全 Rust 会话层

- 用 modal/chart/地点/status 的 C ABI + `emberfall-text` 补齐桌面菜单类 UI；是否把 `GameSession` 重写到 Rust 另行评估。
- 首版（2026-12-17，见 [docs/phase-reports/phase-7.md](phase-reports/phase-7.md)）：已实现标题/系统菜单/读取存档/环境设定、桌面存档槽（`sav/emberfall-desktop-slot1.sav` 原子写）与 `--ui-capture` 无头菜单抓图，未扩展 C ABI/Android；会话层评估结论为**维持 D3（保留 C++ `GameSession`）**；modal/chart/地点/status 与鉴赏 UI 留待后续迭代。

### Phase 8（Android 正式替代收口）— 真机验收矩阵与剩余特效族迁移

- 背景：Phase 0–7 已使 Android 运行在 Rust cdylib + wgpu 呈现/合成链路上（首版特效子集 + 100% 自动回退软件 `Layers`），并在 TB375FC 上完成开屏 0 像素差异与部分功能真机抽查。要判定「Android 正式替代原渲染」仍需补齐真机全功能矩阵与剩余特效族迁移；计划与逐项证据登记在 `docs/phase-reports/phase-8.md`（执行中更新）。
- 任务：
  1. **真机验收矩阵**（优先已连接真机 TB375FC：Android 16 / Mali-G615 MC5 / Vulkan 1.3；API 26 设备/模拟器作补充）：
     - 基础链路：启动 → 开场 → 标题；新的游戏；读取存档 / 快速存档 / 覆盖确认；系统菜单全部项（存档、读取、环境设定、文本记录/回想、隐藏对话框、TextSkip、自动模式、回到游戏、结束游戏）；环境设定全部页（音效、画面·文本、彩蛋、滑条/角色音量/阅读字号）；返回剧情继续推进。
     - 扩展链路：鉴赏（CG 鉴赏、回想、音乐鉴赏、影片鉴赏）、影片播放/跳过与 `codecerror` 分支、流程图（chart）、小游戏 / 背包 / 商店、旧输入日志回放（`GameRunner`）、TYN `split` 导出包启动。
     - 每项记录：操作步骤、截图（`build/device/phase8-*.png`）、GPU 统计日志（`story_gpu/legacy/scene_gpu/scene_legacy/failures`）、`logcat` FATAL/ANR 扫描、结果表（通过/失败/阻塞 + 备注）；长跑 5–10 分钟自动推进检查进程存活/内存/无 fatal；记录性能基线（`avg_us`、帧耗时/间隔、内存）。
  2. **剩余特效族迁移（Phase 4c 续）**：
     - 按真实游戏 `scene_legacy` 触发频率排优先级分批推进：先高频家族（如 77/126/52 等），再 9/61/65 与其余整屏着色类、几何/重采样类、有状态/粒子类、自读目标类（RTT），以及 96 种 wipe、末槽激活/backdrop/saved_/overlap 等当前触发整帧回退的路径。
     - 每批要求：C++ `prepare_gpu_story()` 发射受支持 op（任一不支持则原子丢弃回退）、Rust `layer_compose`/WGSL 整数等价实现、host 双后端逐字节差分（CPU oracle vs GPU，含参数边界与随机组合）、真机 `failures=0` 且 `scene_legacy` 占比下降；目标：固定开场/正文场景 `scene_legacy` 由 347/1068 降至 <20%（或完成高频家族清单），软件回退保持 100%。
  3. **打包与发布收尾**：
     - 评估并实现 `--layout single` / static FFmpeg 的 Rust APK（如单包发布需要）；Windows/WSL 发布链回归（可选）。
     - 新 APK 不覆盖既有基线文件名；同签名覆盖升级；`apksigner` v2/v3、`zipalign -P 16 -c 4`、16KB 页与 `lib/` 仅 `libsystemnnn.so` + 5 个 FFmpeg 库校验。
  4. **验收门禁与记录**：
     - `cargo test --locked`、`cargo deny check licenses bans sources`、C++ `ctest` 21/21、Android JVM 回归（`MovieContinuationTest`/`PcSaveInteropTest`/`GameSaveTest` 等）、`platform/ffi/tools/check_jni_exports.py`、APK 校验与真机矩阵结果全部登记到 `docs/phase-reports/phase-8.md`；每批改动提交一次，阶段完成记录提交哈希。
- 验收：
  - 真机验收矩阵逐项有记录（截图/日志/结果），无 FATAL/ANR，进程存活，GPU `failures=0`；
  - 高频特效族迁移后真机 `scene_legacy` 明显下降且与软件 oracle 逐字节一致（host 差分测试通过），未迁移项 100% 回退；
  - 门禁全绿、APK 校验通过且可同签名覆盖升级；对照 0.8.1 行为无回归。

## 5. 测试与验证策略

| 层面 | 手段 | 现状可复用资产 |
|---|---|---|
| C++ 核心回归 | 保持 `ctest` 可复现子集全量（script/image/archive/png/render/scene/legacy-chart/asset-panel/surface-binding/config-audit）；`emberfall-android-jvm` 需 `SYSTEMNNN_GAME_ROOT` 或样本目录（依赖作者路径 `platform/scene/CMakeLists.txt:66,88,132,176-185`），`nnn_config_audit.py:365` 默认 upstream 不存在归可选；Phase 0 记录可复现子集基线 | `core/CMakeLists.txt:128-253`、`platform/scene/CMakeLists.txt:29-200` |
| FFI 一致性 | Rust 集成测试驱动会话，与 `nnn-scene-player` 抓帧 PNG/JSON、快照字节、PC 存档导出逐字节比对 | `platform/scene/src/player.cpp`、`platform/scene/tests/fixtures` |
| 存档兼容回归 | 旧版快照 v1–18、旧档/`sysfile*`/`emberfall-system.cfg` v4/`emberfall.chart/`/`emberfall.read/.ext/.gallery`/`emberfall.last-slot`/`result.sav`/`MINICG` 的读取兼容与字节输出不变；输入日志回放（`GameRunner.java:35,946-957`） | `platform/scene/src/game_session.cpp:50,4972,5075-5240`、`platform/scene/src/pc_save.cpp:430`、`platform/scene/src/save_layout.cpp:16` |
| Android 真机验收 | 真机（优先，非模拟器）安装新 APK：固定入口/存档点采集 `screencap` 帧与 0.8.1 基线逐字节对比（登记裁剪区、采集步骤与阈值；仓库当前无自动截图对比与性能基线流程，`platform/android/tests/device/StoryPlaneInvalidationProbe.java` 未被调用，需纳入设备探针）；性能基线：帧间隔/`SurfaceTexture` 时间戳/`dumpsys gfxinfo` 采样并记录数值格式；`adb logcat` 扫描；`llvm-nm` 契约核对；`zipalign -P 16 -c 4`（`build_player.py:132,143`）与 16KB 页校验；历史验收范围参考 `platform/android/README.md:113-117`（含 0.6.3 未做真机回归的说明） | `platform/android/README.md:113-117`、`platform/android/build_player.py:132,143` |
| 渲染等价性 | 软件 `Layers` 作 oracle；新增双后端差分测试框架（同一场景脚本驱动软件/GPU 后端，headless wgpu offscreen + readback 字节差分；`render_tests` 不能原样跑 GPU 后端）；未移植项回退软件；容差偏离单独登记 | `platform/render/tests/render_tests.cpp:18,42-51` |
| 文字平面 | 桌面阶段排版/注音/平面键单测移植 Java 测试向量；Android 阶段复用现有 Java 测试 | `platform/android/tests/DialogueLayoutTest.java`、`DialogueMarkupTest.java`、`MessagePlaneTokenTest.java` |
| 音频 | 对比 `nnn-scene-player --wav` / `--audio-stats` 的 PCM 与统计；桌面 cpal 设备率测试；Android `DeviceAudio` 无欠载 | `core/tools/deadendaegis_audio_check.cpp`、`platform/scene/src/audio_export.cpp` |
| JNI 契约 | 新增测试：解析 `NativeGame.java`/`NativeUiPreview.java`/`MoviePlayback.java` 的 `native` 声明与 `llvm-nm -D --defined-only libsystemnnn.so` 对比，判据「Java 声明 ⊆ 导出集合」+ 导出白名单（现状约 168 导出 vs 157 声明）；同一符号无重复定义 | `platform/android/player/java/NativeGame.java:14-186`、`platform/android/player/player_jni.cpp:665,1508` |
| 日常回归必跑 | `MovieContinuationTest`（`platform/scene/CMakeLists.txt:158`，提交 78083a6 的 daily check）、同签名覆盖升级（`README.md:17`、`BUILDING.md:17`、`build_player.py:133-141`）、旧输入日志回放、最低 API 26 多设备矩阵 | `platform/scene/CMakeLists.txt:158` |

## 6. 风险与缓解

| 风险 | 说明 | 缓解 |
|---|---|---|
| macOS 主机 Android 构建链 | `build_player.py` 硬读 `LOCALAPPDATA`（`:54`）、依赖 WSL 与 `.exe` 工具（`:62-77,110-143`）；FFmpeg 下载无 sha256（`:30-37`）、构建脚本限 x86-64 Linux + `flock`；本机 SDK/NDK/JDK 环境变量未设；不打通则无法真机验收 | Phase 0 首要任务：脚本参数化 + 下载固定哈希校验 + FFmpeg 本地 NDK 构建（失败回退容器/缓存，D9）；过渡期保留原 Windows/WSL 发布链路；实在受阻时允许先以无影片 stub 构建开发机验证（不发布） |
| Rust/C++ 混合链接（Android） | `--no-undefined`、`--exclude-libs,ALL`（隐藏静态库符号）、16KB 页对齐、`c++_static`、libc++/unwind 与 Rust link 顺序；rustc cdylib 默认只导出 Rust `#[no_mangle]` 符号；cdylib 产物体积/符号裁剪 | Phase 0 冒烟实测并固化 rustc 链接参数（`.cargo/config.toml`/build.rs）：`--whole-archive`、`--gc-sections`、version script/自定义导出清单、`llvm-strip`；ELF 校验脚本进测试 |
| JNI 符号共存与迁移 | 同一 `Java_*` 不得两侧重复定义；漏导出/多导出（现状多 10 个额外导出）；jlong 是 C++ 对象地址；`present()` 被多个 legacy 路径复用，只迁局部方法会导致标题/开场无画面 | 全部 `Java_*` 由 Rust 薄跳板导出、legacy 改名经薄 C ABI 调用；呈现相关 JNI 整组迁移；迁移即从 legacy 侧移除；「Java 声明 ⊆ 导出 + 白名单」契约测试；句柄同一时刻仅一侧 owner |
| wgpu Android 兼容 | 真机 Vulkan 驱动差异；模拟器仅 GLES；Surface 生命周期随 Activity/前后台；`createSurface` 在 UI 线程、`present` 在 worker；`presentStoryFrame` 与 `SurfaceTexture.getTimestamp()` 比较 | 参考 `wgpu-in-app` 模式；显式启用 `vulkan,gles,wgsl,std`（`default-features=false`）固定特性集；明确 wgpu Surface/Device 线程归属；沿用 Android 现有前后台暂停与影片交接测试；提交前取 monotonic 时间戳；真机矩阵优先 |
| 验收可测性 | 仓库无自动截图对比与性能基线流程；`StoryPlaneInvalidationProbe.java` 未接入；`render_tests` 只测软件 `Layers` | Phase 2 起新增设备侧采集探针/脚本与基线数值记录格式；新建 headless 双后端差分测试框架；`fixtures` 与本地游戏目录双轨 |
| wgpu 高频 breaking | 2026 年内 28→31 四个大版本；31.0.1 当前最新 | 精确锁定 `=31.0.1` 并显式声明 features；wgpu 依赖收敛于 `emberfall-gpu` 单 crate；升级作为独立 PR 加差分测试 |
| 像素逐字节等价 | 软件路径为整数位运算（`>>8`、`+50/100`、`/255+127`、`Source32Mmx`），浮点 shader 结果会偏差 | WGSL 用整数语义复刻；软件 oracle 差分；未移植项回退；容差偏离必须登记评审 |
| 特效/转场体量 | 103 个可配置编号 + 17 个基础编号、`advance()` 约 52 个编号、96 转场、状态 struct 10 个 | 只下放像素绘制、状态留 C++；按家族分批；长期保留软件回退，不阻塞主干 |
| FFI 安全 | 异常/生命周期/线程（VM 单线程、RuntimeContext 锁、GameAudio submit/pull 分线程）；panic 跨 FFI 为 UB | catch-all + Rust `catch_unwind`；opaque handle + 明确所有权/释放函数；头文件线程契约与回调不可重入；`ef_abi_version()` + DTO size 校验 + `sizeof/offsetof` 静态断言；Rust `Send/Sync` 保守标注 |
| 每帧上传/回读 | Phase 2 整帧 RGB8 上传 ~1.4–6 MiB/帧；读回（缩略图/GET/截屏层/快照）同步阻塞 | 持久 staging buffer + 纹理池；Phase 3 后消除整帧上传；混合后端期间允许回读/上传，随迁移收敛；回读仅在存档/抓图时发生 |
| 文字栈差异（桌面） | 注音/强调/`nextX`/隧道解码语义在 Java 实现里细节多 | 以 Java 实现与测试向量为基准逐项移植；截图差分登记字体差异；排在 Android 主链路之后 |
| FFmpeg 与影片 | 8.1.3 交叉编译脚本限 Linux；`movie_jni.cpp` 依赖 Android Surface | Android 保留 C++ FFmpeg 通路（legacy JNI）；桌面首版不做影片 |
| 许可与供应链 | 项目 GPL-2.0-only + LGPL FFmpeg；APK 内许可资产为硬编码清单（`build_player.py:81-107`）；新增 Rust crates（均 MIT/Apache/BSD-3，与 GPL-2.0-only 兼容）需纳入；codeload 下载无校验；签名口令硬编码 | 按 Cargo 元数据生成许可文本并同步 APK `assets/licenses` 与 `THIRD_PARTY_NOTICES.md`（含 Apache NOTICE）；`cargo-deny`/`cargo-audit`/`rust-toolchain.toml` + 提交 `Cargo.lock`/`--locked`；FFmpeg 下载固定 sha256 + `--proto '=https'`；签名口令环境变量化（0600） |
| 范围膨胀 | Java UI 71 个源文件（`*Panel` 21 个）约 2.3 万行，不可一次迁完 | 各 Phase 明确非目标；Android 面板 UI 不迁；桌面首版只做剧情回放 |

## 7. 剩余实测项（已按推荐定案，下列为落地时需实测确认的节点）

> 原 §7 的 6 项待确认事项已按推荐定案为 D9–D14（见 §3），不再作为开放问题；以下仅列出需要实测数据或闸门判定的落地节点。

1. FFmpeg 本地构建（D9）：Phase 0 验证 macOS + NDK 直接交叉编译 `build_movie_codec.sh` 的可行性（可移植锁、`prebuilt/<host>`、Rosetta），失败才触发容器/缓存回退。
2. Phase 0 冒烟闸门（D11）：`llvm-nm -D` 实测 Rust cdylib 链接 C++ 静态库后的符号导出、16KB 页与 `--no-undefined`；不通过则切到 staticlib 备选方案。
3. bindgen 冒烟（D13）：Phase 0 验证本机 libclang 生成绑定；同时提交预生成 `bindings.rs`，确保无 libclang 的构建机也能编译。
4. 真机数据采集（D12）：在 TB375FC 真机与 Android 模拟器（GLES 回退）上记录 wgpu Vulkan/GLES 行为、安全区 insets 表现，以及与 0.8.1 基线 APK 同设备的性能数值（帧耗时/帧间隔/内存/体积）。
5. Phase 4a 协议冻结（D14）：`effect_state`/粒子状态上传缓冲的 wire format 与混合后端操作路由在 Phase 4a 设计评审后冻结。
