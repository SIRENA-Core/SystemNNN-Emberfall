# Phase 2 实施记录：Rust cdylib 接管 `libsystemnnn.so` + wgpu Presenter（真机闭环）

- 日期：2026-12-17
- 状态：完成并通过真机验收（2a、2b 两个提交）
- 对应计划：`docs/rust-wgpu-migration-plan.md` Phase 2（相关决策 D8、D10、D11、D14）
- 提交：2a = `e53eb25`；2b = 见本文件所在提交

## 1. Phase 2a — Rust cdylib 接管 libsystemnnn.so 与 JNI 薄跳板

### 完成内容
- **C++ legacy JNI 内部化**：`player_jni.cpp` / `ui_preview_jni.cpp` / `movie_jni.cpp` 的 JNI 符号宏在 `EF_LEGACY_JNI` 下改名为 `ef_legacy_NativeGame_*` / `ef_legacy_NativeUiPreview_*` / `ef_legacy_MoviePlayback_*`（仅宏改名，逻辑不变）；`platform/ffi/CMakeLists.txt` 新增可选静态库 `emberfall-legacy-jni`（编译三个 JNI 源文件，`EF_LEGACY_JNI=1`，include player/scene/render/core/FFmpeg）。
- **Rust 薄跳板**：`platform/ffi/tools/gen_jni_trampolines.py` 解析三个 Java 类的 `static native` 声明并生成 `crates/emberfall-android/src/legacy_trampolines.rs`（3582 行，185 个 `Java_com_tyranor_runtime_systemnnn_*` 导出，参数类型按 JNI ABI 映射，原样转发 `ef_legacy_*`）；`--check` 校验生成物一致。保留 2 个 `Java_com_emberfall_smoke_Smoke_*` 冒烟导出。
- **链接集成**：`crates/nnn-sys/build.rs` 在 Android 目标下定位 FFmpeg root（`EMBERFALL_MOVIE_CODEC_ROOT` 或 `build/tyranor/movie-codec-arm64/8.1.3`）、cmake 开启 `EMBERFALL_ANDROID_LEGACY_JNI`、链接 `emberfall-legacy-jni` + FFmpeg 五库（dylib）+ `android`/`jnigraphics`/`log`/`m`，保持 `--exclude-libs,ALL`、`-z max-page-size=16384`、`--no-undefined`。
- **打包**：`platform/android/build_player.py` 新增 `--native {cxx,rust}`（默认 `cxx` 行为不变）；`rust` 分支调用 `cargo ndk -t arm64-v8a -P 26 build --locked --release -p emberfall-android`，产物落 `build/tyranor/rust-arm64/` 不覆盖基线目录；默认输出名加 `-rust` 后缀避免覆盖基线 APK。
- **符号契约**：`platform/ffi/tools/check_jni_exports.py` 解析 Java 声明与 `llvm-nm -D` 对比，断言「Java 声明 ⊆ 导出」且无多余 `Java_com_tyranor_*`。

### 验证
- 符号：NativeGame=157、NativeUiPreview=20、MoviePlayback=8 → 185 个 `Java_com_tyranor_*` 全导出 + 2 smoke，无多余；无 `ef_legacy_*` 动态导出；LOAD 对齐 0x4000。
- NEEDED：`libavformat/libavcodec/libswscale/libswresample/libavutil/libandroid/libjnigraphics/liblog/libm/libdl/libc.so`（无 `libc++_shared.so`）。
- release `.so`：`target/aarch64-linux-android/release/libsystemnnn.so` 4,275,120 字节，sha256 `27d8fdf9…6aa50`。
- APK：`build/tyranor/SystemNNN-Emberfall-0.8.1-rust-arm64.apk` 7,730,840 字节，sha256 `fb09143b…c0045`；apksigner/zipalign 通过；基线 APK sha256 保持 `60042aa3…09d47`。
- 真机（TB375FC）：升级安装成功，`FOLDER_PATH` 直接进入游戏开场画面，点击推进剧情正常，进程存活、无 FATAL 日志（`build/device/phase2a-game.png` / `phase2a-game2.png`）。

## 2. Phase 2b — wgpu 31.0.1 Presenter（真机闭环）

### 完成内容
- **`crates/emberfall-gpu`**：
  - 依赖（仅 Android 目标）：`wgpu`（workspace 锁定 `=31.0.1`，features `vulkan,gles,wgsl,std`）、`pollster 1.0.1`、`raw-window-handle 0.6.2`。
  - `presenter.rs`：惰性初始化 `wgpu::Instance` → 经 `create_surface_unsafe(SurfaceTargetUnsafe::RawHandle{ AndroidNdkWindowHandle })` 包装 `ANativeWindow*` → `request_adapter/request_device`；Surface 配置优先非 sRGB 格式（实测选中 `Rgba8Unorm`）、`alpha=Inherit`（caps 首选）、`present=Fifo`、`extent=逻辑画布尺寸`；全屏 3 顶点 WGSL 直通采样（`Nearest`，1:1 像素），RGB8→RGBA8（alpha=255）CPU 转换后 `queue.write_texture` 上传 `Rgba8Unorm` 源纹理；`queue.submit` + `Queue::present(frame)`；`Lost/Outdated` reconfigure 重试一次，失败返回 0 交回软件路径；初始化失败一次后禁用；窗口切换重建 Surface；`ef_android_wgpu_release(window)` 先释放 wgpu Surface；`catch_unwind` 包裹全部导出；host 侧保留 RGB8→RGBA8 纯函数单测。
  - 日志标签 `EmberfallGpu`：初始化 `adapter="…" backend=Vulkan … window=0x… configured format=… alpha=… present=… extent=…`；每 300 帧 `present frames=N avg_us=… last_us=… extent=… format=… failures=N`；失败/禁用限频日志。
- **C++ 钩子**：
  - 新增 `platform/android/player/gpu_present.hpp`：`EF_GPU_PRESENTER` 下声明 `ef_android_wgpu_present/release` 并提供 `try_gpu_present()`/`release_gpu_surface()`；未定义时 inline no-op（基线 C++ 构建不变）。
  - `player_jni.cpp` 的 `present(Player&)` 两个 `surface->submit` lambda 内在软件路径之前尝试 `try_gpu_present(window, src)`，成功则设置 `repaint=false`（第二路径 `posted=true`）并以调用前 `steady_clock` 值作为 `queued_at`（保证 SurfaceTexture 时间戳 ≥ 返回值，兼容 Java `quickLoadNotice`）；失败回退原 `ANativeWindow_lock`/`copy_scene_rgba`/`unlockAndPost`。
  - `surface_binding.hpp`：`invalidate()` 在释放 `ANativeWindow` 前先调用 `release_gpu_surface(old)`。
  - `platform/ffi/CMakeLists.txt`：legacy JNI 目标额外定义 `EF_GPU_PRESENTER=1`。
- **`crates/emberfall-android`**：依赖 `emberfall-gpu`；新增 `JNI_OnLoad`（返回 `JNI_VERSION_1_6`，调用 `link_anchor()` 保活）；因 rustc cdylib 仅导出根 crate 的 `#[no_mangle]` 符号，在根 crate 定义 `ef_android_wgpu_present/release` 包装转发。
- **wgpu 31 API 适配点**：`SurfaceConfiguration.color_space`（`SurfaceColorSpace::Auto`）、`get_current_texture()` 返回 `CurrentSurfaceTexture` 枚举、`Queue::present(frame)`、`DeviceDescriptor` 用 `..Default::default()`（含 `default_queue/experimental_features` 等）、`InstanceDescriptor::new_without_display_handle()`、`PipelineLayoutDescriptor.bind_group_layouts: &[Option<&Layout>]` + `immediate_size`、新增 `multiview_mask/depth_slice/...` 字段、`has_srgb_suffix()` 等。

### 验证
- 宿主：`cargo test --locked` 全绿（emberfall-gpu 5 项 + phase0/1）；`cargo deny check licenses bans sources` 通过（deny.toml 无需改动）；`check_jni_exports.py`：185 tyranor + 2 smoke + `JNI_OnLoad` + `ef_android_wgpu_present/release`，无多余。
- Android `.so`：`target/aarch64-linux-android/release/libsystemnnn.so` 11,442,144 字节，sha256 `4bd44064…891f8`；LOAD 对齐 0x4000；NEEDED **无** `libvulkan/libEGL/libGLESv2`（wgpu 动态加载）与 `libc++_shared.so`。
- APK：`build/tyranor/SystemNNN-Emberfall-0.8.1-rust-wgpu-arm64.apk` 12,711,576 字节，sha256 `bdd48149…6f85`；apksigner/zipalign/unzip 通过；基线 APK 与 Phase 2a APK 未被覆盖。
- 真机（TB375FC，MT8792 / Mali-G615 MC5，Android 16）：
  - logcat：`EmberfallGpu: adapter="Mali-G615 MC5" backend=Vulkan device_type=IntegratedGpu driver_info="v1.r44p1-…" vendor=0x13b5`；`configured format=Rgba8Unorm alpha=Inherit present=Fifo extent=1280x720 caps_formats=[Rgba8UnormSrgb, Rgba8Unorm, Rgba16Float, Rgb10a2Unorm]`。
  - 帧计数：300 → 2100 帧持续输出，`failures=0`，`avg_us` 3830 → 4213，`last_us` ≈ 3.0–4.9 ms（1280×720，含 CPU RGB→RGBA 转换、上传、submit 与 present）。
  - 开屏截图 `build/device/phase2b-game.png` 与基线 `build/device/baseline-game.png` 在状态栏以下（y≥100）**5,122,560 像素 0 差异、maxdiff=0**（逐字节一致）。
  - 点击推进到标题页（`build/device/phase2b-game2.png`，文字平面/按钮/标题画面正常）；按 HOME 后恢复前台继续呈现（帧计数递增、进程存活、无 FATAL）。

## 3. 偏离与备注
- **呈现链路的迁移形态**：JNI 入口仍由 legacy C++ 实现（经 Rust 薄跳板），实际像素呈现由 Rust wgpu Presenter 经 C ABI 钩子完成，而非把 `createSurface/.../presentStoryFrame/tick` 等 JNI 本体改写到 Rust。采用校准阶段列出的替代形态「Player/token 留在 C++，wgpu 仅作呈现后端」，避免句柄/标题/开场/菜单背景 `present()` 链路断裂；钩子已覆盖所有 `present()` 调用点（含 `tick/tickStory/advanceOpening/configureMenuBackground/restoreSnapshot` 内部）。后续如需可将该组 JNI 本体迁入 Rust。
- APK 体积 7.26 MB → 12.71 MB（wgpu + naga），strip 后 `.so` 8.12 MB；后续 Phase 4 收敛特性/裁剪可优化。
- 真机 alpha mode 选到 `Inherit`（capabilities 首选），画面/截图像素与基线一致。
- 基线软件呈现路径未埋点耗时，2b 仅记录 wgpu 侧 CPU 呈现耗时（3.8–4.2 ms/帧）；同设备 0.8.1 基线数值对比待后续统一测量。
- 首次 GPU 初始化（设备创建/管线编译）在首帧同步发生（真机观察到约 10ms 级初始化日志间隙），未阻塞启动。
- `JNI_OnLoad` 为 Phase 2b 新增导出（返回 JNI 1.6 并 `link_anchor`），不影响 Java 加载。

## 4. 下一步（Phase 3）
按计划 §4 Phase 3：Android GPU 合成——Java 文字平面 Bitmap 上传为 GPU 纹理，WGSL 实现「预乘消息平面 over + 槽 N-1 + floating 仅上屏」合成，`ScreenLayerFrame` 等价路径与 `EFFECT_GET`/缩略图/PC 存档读回走 RTT + `copy_texture_to_buffer`；保留 plane 契约与消息平面对象身份；真机逐字节对比截图/缩略图。
