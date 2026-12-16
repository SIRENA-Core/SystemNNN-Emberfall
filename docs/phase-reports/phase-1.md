# Phase 1 实施记录：C ABI 门面（core + scene）与 Rust 安全封装

- 日期：2026-12-17
- 状态：完成并通过宿主对拍验收
- 对应计划：`docs/rust-wgpu-migration-plan.md` Phase 1
- 提交：见本文件所在提交

## 1. 完成内容

### 1.1 C ABI 门面（`platform/ffi/`，EF_ABI_VERSION = 2，127 个函数）
- `emberfall_c.h`（669 行，C11/C++17 双兼容）：全部 Phase 1 函数组与 DTO。
  - 公共：`ef_abi_version`（2）、`ef_version_string`（`emberfall-c/2 phase1`）、线程局部 `ef_last_error`、`ef_bytes` + `ef_bytes_free`（malloc 约定）、C/Rust 布局断言。
  - Runtime：`ef_runtime_create/fork/free` + 参数 `get/set/update/snapshot_parameters`（NNNPARAM 全量升序导出，129 项）。
  - 会话：`ef_session_create/create_ui_preview/destroy`、`step`、`step_timing`（含 `ef_overlap_capture_cb`）、`state`（深拷贝 `ef_frame_state`）、`pace/frame_ms/mode/needs_redraw/overlap_type/reset_frame_pacing`。
  - 输入门控与文本：`request_advance/auto_ready/auto_remaining_ms/skip_*/script_restrictions/begin_player_line/text_*/visible_text/text_fraction/append_prefix/settings_*` 等。
  - 画面与平面：`copy_surface`/`borrow_surface`（借用/拷贝区分）、`ef_plane` 消息平面句柄（保持 shared_ptr 指针身份）、`set/clear_message_plane`、`needs_message_plane`、`expected_plane_key`（6 个 int32）、`after_present`、`screen_layer_*`、`capture_screen_layer`、`ef_screen_frame`（take/free/info/copy_composed/copy_without_ui/composite 原地缓冲语义）、`commit_screen_capture`、`layers`（32 槽）、`get_stats`。
  - 地点/杂项：`places`/`place_characters`/`place_mode`、`warnings`、`variable`/`named_variable`/`set_story_variable`、`script_random_state`、`take_system_save_request`/`take_notice`、`take_audio_events`（完整 SystemEvent 字段）。
  - 音频句柄（借用）：`ef_audio_pull`、`sample_rate`、音量/角色/系统语音设置、`apply_runtime_parameters`、`get_stats`、`save/load/inspect_snapshot`。
  - 纹理：`load_texture`/`describe`/`copy_pixels`/`free`。
  - 快照与 PC 存档：`snapshot`、`inspect_snapshot`（字节版 + `ef_snapshot_verify_cb`）、`restore_snapshot`（verify + `keep_music_position/migrate_legacy_system_variables/restart_music`）、`restore_pc_save`、`load_pc_save_candidate`、`export_pc_save`、`export_presented_pc_save`、`save_slot_art`、`pc_save_layout`、`inspect_pc_save`（preview DTO）、`pc_save_versions`/`pc_save_format`。
  - 图表/模态：`ef_frame_state.modal` 完整 DTO（含 `ef_chart*` 句柄包装 `shared_ptr<const ChartView>`）。
- 实现拆分：`emberfall_c.cpp`（960 行，公共/错误/FrameState DTO/Runtime/选项与输入初始化/会话核心与门控文本）、`emberfall_scene.cpp`（676 行，画面/平面/图层/地点/变量/纹理）、`emberfall_save.cpp`（215 行，快照与 PC 存档）、`emberfall_audio.cpp`（241 行，音频句柄）、`emberfall_internal.hpp`（142 行，内部 helper）。
- 回调/语义：`SessionOptions` 回调（`filename_encoder`/`local_clock`/`script_debug_output`）转 C 函数指针表并由 C++ 侧适配为 `std::function`；`queue_audio_events` 显式暴露（默认 1）；空 root/负 replay film 等校验拒绝；`ui_texture` 缺失映射 `EF_STATUS_NOT_FOUND`；`cache_bytes=0` 归默认 96 MiB。
- `tests/header_smoke.c`（277 行，C11）：对 127 个声明函数逐一取址强制链接解析（符号覆盖 127/127），并冒烟 ABI 版本、runtime 参数、options/input 默认值、free 幂等。

### 1.2 Rust 安全封装（`crates/emberfall`）
- 模块：`ffi.rs`、`runtime.rs`、`input.rs`、`options.rs`、`state.rs`、`session.rs`、`audio.rs`、`texture.rs`、`snapshot.rs`、`lib.rs`；`crates/nnn-sys/src/bindings.rs` 经 `regenerate-bindings` 重新生成（2122 行、127 个 `ef_*` 绑定）。
- 关键设计：`SessionOptions` 默认值取自 `ef_session_options_init`；内置 CP932 `filename_encoder`（`encoding_rs::SHIFT_JIS`，`had_errors → None`，无替换字符，two-call 长度约定）；回调 `Box` 移入 `Session` 保址（复用 options 需重设回调）；所有 trampoline `catch_unwind`（encoder 返回 -1、verify 返回 0）；`Session`/`Audio` 非 Send/Sync；owned `FrameState/Selection/Modal/ModalRow/Chart`（Drop 释放）；`MessagePlane`/`ScreenFrame`/`Texture`/`Audio` RAII；verify 回调将 `*const ef_frame_state` 深拷贝为 owned 后再交闭包；所有 `ef_bytes` 即拷即 free。
- 覆盖全部 Phase 1 功能组：步进/状态、门控文本、表面拷贝与借用、消息平面与屏幕帧、图层/统计、地点/变量/音频事件、音频拉取与快照、纹理、快照与 PC 存档、Runtime 参数。
- 依赖：`encoding_rs 0.8.35`；dev-dependencies `png 0.18.1`、`serde_json 1.0.154`（`Cargo.lock` 更新，`--locked` 通过；`deny.toml` 无需改动）。

## 2. 验证证据

- `platform/ffi` 构建（`build/ffi-phase1`）与冒烟：`ef_abi_version=2`、`ef_version_string=emberfall-c/2 phase1`、`ef_runtime_snapshot_parameters count=129`、`header smoke OK`；链接覆盖 127 个 `ef_*` 符号。
- `cargo test --locked`（宿主 macOS）：**12 passed**（phase0 4 + phase1 8）：
  - `runtime_parameter_roundtrip_and_batch`、`options_and_input_defaults_map_ffi`、`cp932_filename_encoder_roundtrip`、`enum_conversion_roundtrip_and_unknowns`
  - `parity_with_scene_player`：对宿主真实游戏 `/Volumes/HUAWEI-M2LITE/game/魔法少女消耗战线 死终Ω神盾/DeadEndAegis [zh]`，用 `build/scene-host-debug/nnn-scene-player --entry sys.spt --limit 2 --verify` 生成黄金 PNG/JSON，Rust 会话复刻 player.cpp 循环驱动到第 1、2 句：**两帧 1280×720 表面与黄金 PNG 逐字节一致**；JSON 的 script/word/width/height/line/message_id/text_index/speaker_hex/raw_hex/display_hex/draws/overlaps/audio_events/transfers 与 enabled layers（slot/effect/tick/from）全部匹配；`read_audio == stats.audio_events == 19`。
  - `snapshot_roundtrip_real_game`：`inspect_snapshot` verify 回调命中且字段一致；新会话 `restore_snapshot` 后核心状态（wait/script/word/dialogue.sequence/message_id/raw_bytes）与原会话一致；二次 `snapshot()` 长度同为 186283 字节、仅 1 字节差异（offset 132052，源于 `Layers::load_snapshot` 将 `output_changed_` 置真，属既有 C++ 行为）。
  - `audio_real_game`：sample_rate、pull/pull_interleaved、stats.events>0、save/inspect/load_snapshot、音量设置与 `apply_runtime_parameters` 均通过。
  - `api_spot_checks_real_game`：MessagePlane 16×8 set/clear/needs/key(6)、layers(32)、places/warnings/随机状态往返、缺失纹理→NOT_FOUND、PC 存档 export/inspect/restore/candidate、UI preview、surface copy/borrow、step_timing、文本门控。
- `cargo deny check licenses bans sources`：通过。

## 3. 偏离与备注
- ABI 头初稿的 `ef_screen_frame_composite` 为「零初始化平面 → 返回 RGBA」，与 `ScreenLayerFrame::composite` 的原地语义（输入预乘消息平面、原地输出不透明 RGBA）不符；已在冻结前改为 `(frame, uint8_t* rgba, stride, len, show_backdrop)` 原地签名并同步 C++ 实现、bindings 与 Rust 封装。
- 命名冲突：统计结构体与函数同名，函数定名为 `ef_session_get_stats`/`ef_audio_get_stats`。
- **旧版快照 v1–18 回归样本不在仓库**：当前版本（18）的 snapshot/inspect/restore 已覆盖；旧版本读取依赖未改动的 C++ 版本开关，留待 Phase 2/5 用真机旧档样本补测。
- `ScreenLayerFrame::composite/commit_screen_capture` 在开场 1–2 句未激活屏幕槽，仅完成接线与冒烟调用；真实像素验证在 Phase 3。
- `ef_texture_desc` 的 `name/source` 字节由调用方用 `ef_bytes_free` 释放（Rust 已封装）；`FrameState` 转换/释放对部分填充安全。
- Session 回调随首个 session 移动（`Box<CallbackState>` 地址稳定）；若复用同一 `SessionOptions` 再建会话需重建 options。

## 4. 下一步（Phase 2）
按计划 §4 Phase 2：Rust cdylib（`emberfall-android`）以全量 `Java_*` 薄跳板 + legacy C++ JNI 静态库接管 `libsystemnnn.so`，用 `emberfall-gpu`（wgpu 31.0.1）替换软件故事呈现路径，真机验证《魔法少女消耗战线 死终Ω神盾》开场与截图对比基线。
