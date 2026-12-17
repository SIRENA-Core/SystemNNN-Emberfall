# Phase 7 实施记录：桌面菜单/存读档/环境设定首版 + 会话层评估

- 日期：2026-12-17
- 状态：完成桌面菜单类 UI 首版（标题/系统菜单/读取存档/环境设定）；「是否全 Rust 会话层」评估结论为**维持 C++ `GameSession`（D3）**
- 对应计划：`docs/rust-wgpu-migration-plan.md` Phase 7（可选/远期，首版）
- 提交：见本文件所在提交

## 1. 完成内容

本轮仅改动 `crates/emberfall-text`（仅桌面依赖）与 `crates/emberfall-desktop`，未改 C++、C ABI（保持 127 函数 / `EF_ABI_VERSION=2`）、Android 与 JNI。

### 1.1 `emberfall-text` 菜单叠加平面
- `render.rs`：新增 `MenuPlaneInput { canvas_width, canvas_height, title, items, selected, detail }` 与 `TextPlaneRenderer::render_menu(&mut self, &MenuPlaneInput) -> PlaneBuffers`：
  - 半透明黑遮罩（premul alpha 180）、居中圆角面板（边框 `[170,180,205]` alpha 120、底色 `[10,13,24]` alpha 232）、标题色 `rgb(120,214,255)`、选中项 `▶ ` 前缀 + `rgb(255,214,120)`、未选中项 `rgb(232,236,245)`、底部提示 `rgb(176,188,210)`；
  - 面板宽安全 clamp（窄画布不 panic）；按可用高度计算可见行数并滚动窗口，保证选中项可见；`selected` 越界夹紧到末项；
  - 新增测试：窄画布 200x120 / 240x180 不 panic 且尺寸正确；320x180 下 30 项 selected=29 与 selected=0 输出不同、selected=100 被夹紧。
- `lib.rs`：导出 `MenuPlaneInput`。

### 1.2 `emberfall-desktop`：存档槽发现与原子写（`saves.rs`，新）
- `SaveEntry { path, label }`；`desktop_slot_path(game)` → `sav/emberfall-desktop-slot1.sav`。
- `slot_key` 对齐 Android `PcStorySave.FILE_NAME`（`platform/android/player/java/PcStorySave.java:24-44`）：仅 `(t?data)(0|[1-9][0-9]{0,3})\.sav(?:\.bak)?`（大小写不敏感、槽号 `< SaveSlots.MAX_MANUAL_SLOTS = 4096`），同一槽 `.sav` 与 `.sav.bak` 并存时只保留 `.sav`；桌面槽收紧为 `emberfall-desktop-slot<1-4 位数字>.sav`（`< 4096`）。
- `list_saves(game, decoder)`：按 mtime 新→旧列槽，用 `Session::inspect_pc_save(&bytes, 0)` 解码摘要并截取 26 字符；无效档保留并标 `（无效存档）`，桌面槽加 `[桌面] ` 前缀。
- `latest_save(game)`：按 mtime 新→旧返回第一个 `inspect_pc_save` 解析成功的槽；全无效返回 `None`。
- `write_atomic(path, bytes)`：写 `.name.tmp` + `sync_all` + `rename`；写/sync 失败清理 `.tmp` 后返回错误。
- 单测 5 项：槽名合法/非法表、`.sav`/`.sav.bak` 去重 + mtime 排序（`File::set_modified`）+ 全无效 `latest_save=None`、无效档标注与 `[桌面] ` 前缀、原子替换、写失败清理。

### 1.3 `emberfall-desktop`：菜单状态机与叠加合成（`menu.rs`，新）
- `Screen { Title, Story, System, Load, Settings }`、`SettingsReturn { Title, System }`、`MenuState { screen, selected, settings_return, load_return, load_entries, message }`：`new_title`、`move_selection`（`rem_euclid` 环绕）、`open_system`、`open_load`、`open_settings`、`close_settings`。
- 音量参数 `VOLUME_IDS=[100,101,102,108]`，标签 `音乐音量/音效音量/语音音量/总音量`。
- 菜单项：标题 `新的游戏/继续游戏（无存档）|继续游戏/读取存档/环境设定/退出`；系统菜单 `继续游戏/存档/读取存档/环境设定/回到标题/结束游戏`；`title_items/system_items/volume_items`。
- `composite_plane_over_rgb`：`min(255, src + (dst*(255-a)+127)/255)`，a=0 跳过、a=255 直写；`render_menu_frame` 渲染菜单平面并叠加在剧情帧（尺寸不符/空基帧用黑底）。
- 单测 4 项：导航环绕/重置、菜单项与音量文案、整数 over 合成、整帧叠加与黑底回退。

### 1.4 `emberfall-desktop`：Story 会话扩展（`story.rs`）
- 保存 `StoryOptions` 与 `Runtime`（`Runtime::create(&game)`），`create_session(runtime, options)` 统一构造会话（entry、`standalone_script=false`、音频采样率/启用、`queue_audio_events=false`、`with_runtime` 共享 `RuntimeContext`）。
- **新游戏/回标题**：`reset_new()` 用同一 `runtime` 重建会话并 `reset_desktop_state()`（清消息平面/line 追踪/pending 标志/last_wait 等，`frames=0`；**不清 `last_rgb`**），保留标题页调过的音量。
- **读档**：`load_pc_save_bytes(bytes)` 新建共享同一 `runtime` 的候选会话，调用 `Session::load_pc_save_candidate(bytes, Some(&self.session))`（Android `GameRunner.java:957-961` 同模式），成功后才替换 `self.session` 并重置桌面状态；失败保留原会话（`restore_pc_save` 会 fork runtime，改为候选会话后 `Story.runtime` 与音量链路始终一致）。
- `export_desktop_save`、`save_desktop_slot`（导出 + 原子写桌面槽）、`load_save_path`、`list_saves`、`latest_save`。
- `volume(id)` / `set_volume(id, value)`：clamp 0..100 → `runtime.set_parameter` → `session.audio().apply_runtime_parameters()`。
- `copy_current_frame()`；`write_final_capture_story()`：在 `last_rgb` 非空时用剧情帧写 `final.png`（菜单帧不覆盖）。
- 新增真实游戏集成测试 `real_game_load_reset_and_runtime_lifecycle`：导出存档→音量 55→读档后音量仍 55 且可再设 70→`reset_new` 保留 70→坏存档被拒且原会话仍可 tick/音量不变（只读游戏目录、坏档写临时目录；支持 `EMBERFALL_TEST_GAME` 覆盖，缺失时跳过）。

### 1.5 `emberfall-desktop`：窗口菜单流（`window_app.rs`）
- `WindowApp` 维护 `MenuState` + `TextPlaneRenderer`；标题为启动默认画面（`--no-title` 直接进 Story）；Story 中 `Esc` 打开系统菜单（不再直接退出）。
- 标题：新的游戏（`reset_new` → Story）、继续游戏（`latest_save` 有效档 → 读档 → Story）、读取存档（`open_load(..., Title)`）、环境设定、退出（Esc/退出项走 `exit_app`）。
- 系统菜单：继续游戏、存档（`save_desktop_slot` + `已存档: <name>` 提示）、读取存档（返回 System）、环境设定（音量 ←/→ ±5）、回到标题（`reset_new` + `MenuState::new_title`）、结束游戏。
- 读档成功后 `enter_story`；失败写 `menu.message`（`读取失败: ...`）。
- 菜单屏幕暂停帧调度（`ControlFlow::Wait`），Story 按 `frame_ms` `WaitUntil`；`RedrawRequested` 按屏幕分流剧情帧/菜单帧；`render_menu_view` 取基帧失败时打印 `[desktop] menu base frame failed` 并回退黑底。
- `exit_app`：Story 屏用 presenter 抓最终帧；菜单屏改用 `write_final_capture_story()`（`last_rgb`），初始标题未跑剧情不产生 `final.png`。

### 1.6 CLI 与无头菜单抓图（`cli.rs`、`ui_smoke.rs`、`main.rs`）
- 新选项 `--no-title`（窗口跳过标题）与 `--ui-capture DIR`（无头抓图）；`--ui-capture` 自动强制 `headless=true`（继而 `auto=true`），USAGE synopsis 更新；新增 cli 单测。
- `ui_smoke::run`：最多 120 tick，`tick.error` 立即报错、要求到达 `Wait::Dialogue`（否则报错并给出 finished 原因），成功/失败都只调用一次 `story.shutdown()`；随后用 `copy_current_frame` 写 `story.png`，并用 `menu::render_menu_frame` 写 `title.png`/`sysmenu.png`/`load.png`/`settings.png`。
- `main.rs` 注册 `menu/saves/ui_smoke` 模块；`--ui-capture` 分支先于 headless/窗口分流；窗口入口改为 `window_app::run(story, !options.no_title)`。

## 2. 验证证据

### 门禁（macOS arm64）
- `cargo test --locked`（全 workspace）：**71 passed / 0 failed**（Phase 6 基线 57；新增 desktop 15 项含 cli 3、menu 4、saves 5、story 真实游戏 1、wav 2；emberfall-text 16 项 + `real_game` 1 项）。
- `cargo check --locked -p emberfall-desktop`：**0 warning**（清理了 `SaveEntry.desktop` 与 `Story::game_root/present_current` 死代码）。
- `cargo deny check licenses bans sources`：`bans ok, licenses ok, sources ok`。
- `cargo build --release --locked -p emberfall-desktop`：成功。
- 改动范围：仅 `crates/emberfall-text`（仅 `emberfall-desktop` 依赖）与 `crates/emberfall-desktop`；C++/C ABI/Android/JNI 零改动，Android 产物不受影响。

### 功能验收（release，真实游戏 `DeadEndAegis [zh]`）
- **菜单抓图**：`./target/release/emberfall-desktop --game … --ui-capture build/desktop-ui --no-audio`（不带 `--headless`）→ 退出 0，到达 line 1 对白，输出 5 张 1280x720 PNG：
  `story.png` 21567B、`title.png` 39926B、`sysmenu.png` 49140B、`load.png` 37408B、`settings.png` 40335B。
  人工查看确认：标题（`SystemNNN-Emberfall` + 5 项，选中「新的游戏」高亮）、系统菜单（叠加在剧情帧上，6 项，选中「存档」）、环境设定（4 音量项均 90，提示 `←/→ 调整`）、读取存档（无存档占位提示「（没有可读取的存档）」）、正文（中文对白与对话框正常）。
- **窗口冒烟**：
  - `./target/release/emberfall-desktop --game … --no-title --frames 60 --auto --no-audio` → 退出 0，`stop after 60 frames at Dialogue: frame limit (60) reached`；
  - `./target/release/emberfall-desktop --game … --no-audio`（默认标题菜单）→ 8s `timeout` 退出 124（预期常驻），日志 `window 1280x720 format=Bgra8Unorm alpha=Opaque screen=Title`，无 panic。
- **真实游戏读档/音量生命周期**：`story::tests::real_game_load_reset_and_runtime_lifecycle` 通过（导出存档、读档后音量保持且可继续调整、`reset_new` 保留音量、坏档拒绝且原会话不受影响）。
- **开发者审查**：多代理两轮只读审查。第一轮提出 5 项需修复（Runtime 生命周期、菜单渲染边界、存档槽规则、final 截图被菜单帧覆盖、`--ui-capture` 未强制 headless/忽略 tick.error）；修复代理 `p7-fix-round1` 完成后，第二轮 `p7-review-round2` 逐条核对 5/5 已闭环、无阻断，仅建议清理死代码与注释（已在主会话完成，warning 归零）。

## 3. 偏离与备注
- 菜单首版仅覆盖 标题 / 系统菜单 / 读取存档 / 环境设定 四类；计划提及的 modal/chart/地点/status 与鉴赏（CG/回想/音乐/影片）、流程图、回看 UI 未做（本轮未扩展 C ABI，后续如需按计划补 modal/chart/place DTO 与 `emberfall-text` 面板）。
- 菜单为简化自绘 UI：标题黑底无原版背景图/CG，无原版贴图、无动画/打字机；读档列表只展示 PC 存档类槽位（`dataN/tdataN(.bak)` 与桌面槽），无缩略图；存档只写桌面专用槽 `sav/emberfall-desktop-slot1.sav`（原子写），不写游戏 `dataN.sav` 槽。
- 菜单交互（键鼠点击、窗口内切屏）未做 GUI 自动化：靠 `MenuState` 单测、`render_menu_frame` 单测、`--ui-capture` 截图与窗口冒烟（进程退出码/日志）验证；未对窗口做像素截图。
- 真实游戏目录未被写入（集成测试仅在临时目录写坏档）；`build/desktop-ui` 为未跟踪验证产物。
- 残余风险（低）：候选会话共享 `RuntimeContext` 时，C++ `Impl::load_pc_save` 在极靠后的校验失败前可能已改写共享 runtime 的 skip/automode/系统姓名（`platform/scene/src/game_session.cpp:4718-4728`）；常规格式/版本/模式/槽位校验都在此之前失败，故影响面限尾段失败。若要彻底隔离需 C ABI 增加 session runtime 访问或 C++ 调整，本轮不做。
- Linux/Windows 未在本机验证；新增代码按跨平台 API 编写。

## 4. 「是否最终全 Rust 会话层」评估结论

**结论：维持决策 D3——长期保留 C++ `GameSession`，经 C ABI 暴露，不重写。**（证据来自只读调研代理 `p7-session-eval`，主会话抽查关键数字一致。）

量化现状：
- `platform/scene/src/game_session.cpp` 6444 行（`Impl` 约 5100 行）；头文件 137 个公共方法、`Wait` 11 状态；`scene_tests.cpp` 5117 行、`render_tests.cpp` 1739 行、ctest 22 项（含 `MovieContinuationTest`）。
- C ABI `platform/ffi/emberfall_c.h` 670 行 / 127 个 `ef_*`（会话 83 个，v2）；Rust `Session` 安全封装 75 个 `pub fn`。
- 强耦合：`game_session.cpp` 231 处引用 core `RuntimeContext`/`GameAudio`/调度器；35 处 `Layers/Surface/MessagePlane`；快照内嵌 VM/Scheduler/Layers 序列化（v1–18）；软件渲染器 `layers.cpp` 1638 行、`effects.cpp` 4432 行、`wipes.cpp` 758 行仍为 C++，wgpu 侧仅 2 种 layer op；`emberfall-host` 仍为 4 行占位。

重写代价与风险：
- 需逐字节复刻快照 v1–18、旧档 `sysfile*`/cfg v4/chart/read/gallery/last-slot/`result.sav`/MINICG、PC 存档导出逐字节，并重建现有与 `nnn-scene-player` 的对拍 oracle 与 5117 行 `scene_tests` 等价回归；
- Android `player_jni.cpp:358` 直接持有 C++ `GameSession`（16 处直接调用，186 个 `Java_*` 薄跳板转发 `ef_legacy_*`），其中面板/存档类 JNI 按 D10 永久保留 legacy 路径，全量迁移需同步解耦；
- 收益低：现有 C ABI/对拍/ctest/真机回归网已稳定，会话层继续留在 C++ 不影响 Rust 胶水层与 wgpu 渲染演进。

增量路线（若后续减少 C++ 依赖）：优先迁移只读解析类（PC 存档 `inspect_pc_save`、快照校验、gallery/chart 格式，文本解码 `decode.rs` 已迁）；写路径保留 C++ 并以现有测试为 oracle；桌面 UI 后续按计划经 C ABI 补 modal/chart/地点 DTO。

未来若要做全量迁移的前置条件：① Rust 侧建立 v1–18 + 旧档 fixtures 的独立逐字节 oracle 并移植 `scene_tests`；② core（VM、调度、`GameAudio`、effects、wipes）有 Rust 等价实现或稳定 C ABI 调用面；③ Android legacy JNI 全部解耦；④ 依赖作者路径的 `android-jvm` 测试改为 CI 可运行；⑤ 建立同设备性能基线。

## 5. 收尾
Phase 0–6 已完成的基础上，Phase 7 首版（桌面标题/系统菜单/读取存档/环境设定 + 桌面存档槽 + 无头菜单抓图）完成并经两轮只读审查闭环；会话层「是否全 Rust」评估落地为维持 D3。鉴赏/图表/modal/地点/status 等更完整的桌面 UI 仍属计划远期项，可按需继续。
