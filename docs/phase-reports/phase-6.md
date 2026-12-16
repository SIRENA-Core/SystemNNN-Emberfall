# Phase 6 实施记录：桌面宿主（winit + wgpu + cpal + 文字平面）剧情回放

- 日期：2026-12-17
- 状态：完成 macOS 宿主验收（Phase 0–6 计划主体完成；Phase 7 为计划内可选/远期项，未实施）
- 对应计划：`docs/rust-wgpu-migration-plan.md` Phase 6（D6/D7）
- 提交：见本文件所在提交

## 1. 完成内容

### 1.1 `crates/emberfall-text`（文本栈）
- `decode.rs`（544 行）：移植 Android `SjisTunnelDecoder` / `GameTextDecoder` 核心——
  - `sjis_ext.bin` canonical 58 隧道（UTF-16LE 映射；`0x3b*0x3a` 上限；avoid={9,10,13,32,44}；rowWidth=58；lead/low index 调整）；ASCII、半角片假名、Windows CP932 单字节特例（`0x80→U+0080`、`0xa0→U+F8F0`、`0xfd..0xff→U+F8F1..F8F3`）；普通双字节 run 用 `encoding_rs::SHIFT_JIS` 严格解码（无 U+FFFD 替换）；`legacy 59` 配置 profile 可选。
  - 单元测试覆盖合成映射/特殊字节/截断错误；真实游戏测试（`tests/real_game.rs`）加载 `sjis_ext.bin` 校验解码。
- `render.rs`（669 行）：`TextPlaneRenderer`（cosmic-text 0.19 + swash）按逻辑画布渲染预乘 RGBA8 消息平面：
  - 底部半透明圆角对话框、说话人行（如「英雄」「美乃梨」「光臣」实测正确）、自动换行正文、编号选项列表与光标；系统字体自动选择（本机 `PingFang SC`）；
  - 输出 `PlaneBuffers { width,height, rgba_premultiplied }` 并构造 `emberfall::MessagePlane`；透明区域 alpha=0、预乘不变量测试通过。
  - 首版限制：无 ruby/强调/`nextX`/姓名贴图/逐字打字机（计划允许的偏离）。

### 1.2 `crates/emberfall-audio`（cpal 输出）
- `lib.rs`（260 行）：默认输出设备 + cpal 流；优先请求会话采样率（不支持时回退设备默认并报告）；`PcmRing`（`ring.rs`，152 行）线程安全环形缓冲，回调出队、欠载以静音填充并计数；`push(&[i16])`、`stats()`、暂停/恢复；`default_output_sample_rate()` 供会话创建前取设备率。
- 单元测试 6 项（入队/出队顺序、奇数样本、溢出、欠载、错误显示）通过。

### 1.3 `crates/emberfall-gpu` 宿主 Presenter
- 新增 `host.rs`（715 行）：`HeadlessPresenter`（wgpu 离屏 `Rgba8Unorm` + 全帧 RGB8→RGBA8 上传 + 全屏直通渲染 + `capture_rgba` 读回）与 `WindowPresenter`（winit 0.30 `Arc<Window>` → wgpu Surface；非 sRGB 格式优先、Fifo、Opaque/Inherit；resize 重建；`present_rgb`、`capture_rgba`）；Android presenter/导出与日志保持不变。
- 宿主测试：headless RGB 往返逐字节一致、非法帧拒绝。

### 1.4 `crates/emberfall-desktop`（bin）
- `cli.rs`（179 行）：手写参数解析：`--game/--entry/--frames/--headless/--auto/--capture/--no-audio/--wav/--wav-start-ms/--wav-ms/--sample-rate/--choice`（含非法值拒绝测试）。
- `story.rs`（719 行）：会话构造（`SessionOptions` 设 entry、采样率、`audio.enabled`、`queue_audio_events=false`；`GameTextDecoder::load(root)`；`TextPlaneRenderer`）、共享帧循环（`pace`/`step_timing`/`state`、`needs_message_plane` 时构建并 `set_message_plane`、`copy_surface(Main)` → Presenter、`after_present`、按 Wait 处理 Dialogue/Choice/Place/Draw/Overlap；Movie/Modal/NativePanel 首版结束回放并报告）、文本行日志与逐句 `line-<n>.png` 捕获、`final.png`、WAV 导出（按 `wav-start-ms/wav-ms` 窗口切片）、`--frames` 上限、自动推进（headless 逐帧，窗口 700ms）。
- `window_app.rs`（216 行）：winit 0.30 `ApplicationHandler` + `ControlFlow::WaitUntil` 帧循环；鼠标点击/空格/回车推进、数字键选项、Esc/关闭退出。
- `wav.rs`（112 行）：16-bit stereo WAV 写入与窗口切片（与 player.cpp AudioExport 数学对齐测试）。
- `main.rs`（129 行）：headless/窗口两种模式的入口、音频设备与 WAV 组合。

## 2. 验证证据

### 宿主（macOS arm64）
- `cargo test --locked`：**57 passed / 0 failed**（既有 31 + 新增 emberfall-text 13 + real_game 1 + emberfall-audio 6 + emberfall-desktop 4 + gpu host 2；含 Metal headless GPU 合成与 host 往返测试）。
- `cargo deny check licenses bans sources`：通过（`deny.toml` 许可列表覆盖 winit/cpal/cosmic-text/swash/fontdb/rustybuzz 等桌面依赖）。
- Android 目标回归：`cargo ndk -t arm64-v8a -P 26 build --locked --release -p emberfall-android` 成功；`check_jni_exports.py` 185 tyranor + 2 smoke 不变（桌面代码不进入 Android 产物）。
- 许可：`gen_rust_licenses.py --update-notices` 重新生成 THIRD_PARTY_NOTICES Rust 小节（现 317 第三方 crates / 171 去重文本；运行 77、宿主 85、构建 10 等分类；r-efi/spirv 等本地无 LICENSE 文件的 crate 保留 SPDX 表达式与仓库地址告警）。

### 功能验收
- **headless 实跑**（release，真实游戏 `DeadEndAegis [zh]`）：
  `./target/release/emberfall-desktop --game … --entry sys.spt --headless --auto --frames 600 --capture build/desktop-release --no-audio`
  → 退出 0，18.5s 跑到 **第 90 句**（`stop after 600 frames at Overlap`），`session lines=90 draws=15 overlaps=36 choices=0 audio_events=52 decodes=35 warnings=1`；`build/desktop-release/line-1..90.png` 与 `final.png` 共 92 个文件。真实中文对白与说话人（美乃梨/光臣/英雄）解码正确，`PingFang SC` 字体；`line-10.png`/`line-89.png` 可见完整 CG + 对话框 + 说话人 + 中文正文。
- **窗口模式冒烟**：`./target/release/emberfall-desktop … --frames 120 --auto --no-audio` → 退出 0，输出 line 1–4 与 `frame limit (120) reached`（winit 窗口创建与事件循环运行成功；自动化环境下未对窗口做像素截图）。
- **音频 WAV 对比**：桌面 `--headless --auto --frames 260 --wav out.wav --wav-ms 3000 --sample-rate 44100 --no-audio` vs `nnn-scene-player --entry sys.spt --limit 8 --wav ref.wav --wav-start-ms 0 --wav-ms 3000`：
  - 两者 WAV 均 44100Hz/2ch/16-bit；比较前 2.88s：**255,751 / 255,780 样本一致（99.99%）**，首个差异在约 2.88s 边界（ref 窗口尾部/会话推进差异）；无音频设备模式下 `AudioOutput` 关闭但混音器照常拉取，PCM 对齐验证成立。
- 文本解码实测样例：line 1「明明是来过很多次的地方，饭冢美乃梨却感到不安」、line 89（光臣）「还是你在担心选拔考试的结果，没有心情吃饭？」。

## 3. 偏离与备注
- 文本渲染为首版：无 ruby（注音）/强调、`nextX` 逐字偏移、原版姓名/窗口贴图、逐字打字机与光标帧；字体来自系统（本机 PingFang SC），行宽/坐标与 Java Canvas 不完全一致；选项列表为简单位置。
- 首版仅剧情回放：标题/菜单/存读档/鉴赏（Phase 7 可选）未实现；`Movie`/`Modal`/`NativePanel` 等待结束回放并打印原因（不崩溃）；无 FFmpeg 桌面影片。
- 窗口模式未做屏幕截图验证（终端无 GUI 自动化），以进程退出 0/日志与 headless 像素验证为准；Linux/Windows 构建未在本机验证（macOS 已通过；winit/wgpu 代码按跨平台 API 编写，Windows/Linux 需 CI 复核）。
- 默认 `--game` 预置了本机外置盘路径（`DEFAULT_GAME`），其它机器需显式传 `--game`（不影响 Android）。
- 新增桌面依赖仅影响宿主构建；Android APK 内容/许可随 build_player 再次生成（`rust-licenses.txt` 会包含完整 Cargo.lock 的许可清单）。
- Phase 7（计划标注可选/远期：桌面菜单/存读档/鉴赏 UI 与是否最终全 Rust 会话层）未实施，按计划保持可选。

## 4. 收尾
Phase 0–6 全部完成并逐阶段提交与记录；Android 真机（TB375FC）与 macOS 桌面均已验收。可选 Phase 7 可在需要桌面完整 UI 时按计划继续。
