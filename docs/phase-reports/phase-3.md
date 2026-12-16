# Phase 3 实施记录：Android GPU 合成（消息平面 + floating + 读回）

- 日期：2026-12-17
- 状态：完成并通过真机验收
- 对应计划：`docs/rust-wgpu-migration-plan.md` Phase 3
- 提交：见本文件所在提交

## 1. 完成内容

### 1.1 Rust wgpu 合成引擎（`crates/emberfall-gpu`）
- `compose.rs`（739 行）：与 C++ 完全一致的整数公式（WGSL `textureLoad → round(v*255.0) → u32` 整数运算）：
  - 消息平面预乘 over：`a==255→src；a==0→dst；否则 min(255u, src + (dst*(255u-a)+127u)/255u)`；
  - floating 仅上屏叠加：`a==0 跳过；否则 min(255u, f + (clean*(255-a)+127)/255)`。
  - 纯 Rust CPU 参考函数与 WGSL 管线；host 侧 `cargo test` 新增 8 项 GPU 测试：Metal headless 离屏渲染 + `copy_texture_to_buffer`（256 字节行对齐）与 CPU 参考**逐字节零差异**，覆盖尺寸 7×5、16×9、13×17、1×1、256×2，边界值 `a/c∈{0,1,127,128,254,255}` 与随机数据，含无 plane/无 floating/floating-only 路径。
  - `wgpu` 依赖对 macOS 宿主启用 `metal` feature（Android 仍 `vulkan,gles,wgsl,std`），`pollster`/`raw-window-handle` 相应调整；`deny.toml` 无需改动。
- `presenter.rs`（+790/-41）：
  - 保留 Phase 2b 全帧 `ef_android_wgpu_present(window, rgb, w, h)` 路径（非 story/回退帧使用）。
  - 新增 `ef_android_wgpu_present_story(window, width, height, scene_rgb, plane_rgba, has_plane, floating_rgba, plane_revision)`：上传场景（RGB8→RGBA8 转换）与预乘消息平面/floating 纹理（按 `plane_revision`+尺寸+存在标志缓存，窗口切换/释放清缓存）；clean 纹理（`Rgba8Unorm`，`RENDER_ATTACHMENT|TEXTURE_BINDING|COPY_SRC`）= scene⊕plane，display 到交换链 = clean⊕floating；失败返回 0 回退软件。
  - 新增 `ef_android_gpu_readback_clean(out_rgb, len, out_width, out_height)`：对最后一次 story clean 纹理 `copy_texture_to_buffer`（256 对齐）→ map/poll → RGB8 拷贝；仅当上次呈现为 story GPU 帧有效，容量不足返回 0 并回填尺寸。
  - 日志 `EmberfallGpu` 周期行扩充：`present frames= avg_us= last_us= extent= format= failures= story_gpu= legacy= plane_uploads= plane_reused= readbacks=`。
- `crates/emberfall-android/src/lib.rs`：根 crate 包装导出 `ef_android_wgpu_present_story`、`ef_android_gpu_readback_clean`（延续 rustc cdylib 根导出规则）。

### 1.2 C++ 侧 GPU story 切分（`platform/render` + `platform/scene`）
- `Layers`（`layers.hpp` +30/-2，`layers.cpp` +139/-6）：
  - 进程级原子递增 `message_revision_`（`set_message_plane` 激活/身份变化、`clear_message_plane` 时更新；主会话修正：仅在消息平面 shared_ptr 身份变化时递增，backdrop/draw_screen_slot 刷新不再使 GPU 纹理缓存失效）。
  - `GpuStoryView prepare_gpu_story()`：仅当 `message_plane_active_ && !overlapping() && !has_overlap_decoration() && !(draw_last && message_draw_screen_slot_) && 平面 tight-packed 合法 && floating 尺寸合法` 时 eligible；执行 `compose_story` 前半（重建 `output_`/`scene_base_`/backdrop、`story_output_` = scene_base_ 或 output_、应用 `message_backdrop_`），**跳过 CPU `blend_message_plane` 与消息平面之后的末槽 draw**，清 dirty/story/output_changed；非 eligible 不改任何可观测状态并返回 false。
  - `after_present_gpu()`：不调用 `surface()`，置 `presented_={w,h,空}` + `presented_gpu_pending_`；`materialize_gpu_pending()` 在 `presented_surface()`/覆盖/清除/快照/读档/新 prepare 等路径按需把 plane blend 物化进 `presented_`（与软件 clean 帧逐字节一致，且避免静止/仅平面更新帧的 CPU blend）；`surface()` 在 GPU fallback 时会先将 base finalize 为完整 clean 帧。
  - `scene_surface()`/`composed_scene()` 语义不变；`save_snapshot`/`load_snapshot`/`inspect_snapshot` 处理 pending。
- `GameSession`（`game_session.hpp` +15，`game_session.cpp` +41/-17）：新增 `GpuStoryFrame{scene, plane, plane_revision, has_plane, has_floating, eligible}`、`prepare_gpu_story_frame()`、`after_present_gpu()`（复用/抽取 after_present 的缩略图位置与 pc_thumbnail_without_message 逻辑，不触发 renderer 的 `surface()`）。
- `StoryCompositor::present`（+14/-1）：新增可选 `GpuSubmitCallback` 参数；needs_plane 且 key 匹配分支在 `set_message_plane` 后先尝试 GPU：`prepare_gpu_story_frame()` eligible 且 `gpu_submit(gpu)` 成功 → `after_present_gpu()` 并返回 Presented；gpu_submit 失败 → 继续原软件路径（`game.surface()` 物化/finalize、floating `display_`、`submit`、`after_present`）；非 eligible 直接原软件路径。
- **主会话修正**：`set_message_plane` 的 `message_revision_` 仅随 plane 身份变化递增（原先 `changed` 含 `had_backdrop||has_backdrop`，存在 LPrintBG 时每次调用都使 revision 递增导致缓存永不命中；修正后缓存语义正确，但实测 Java 每帧推送新 plane 对象，故 `plane_reused` 仍为 0——属生产者内容变化而非缓存失效）。

### 1.3 Android 钩子（`platform/android/player`）
- `gpu_present.hpp`（+65/-4）：新增 `ef_android_wgpu_present_story`/`ef_android_gpu_readback_clean` 声明与 `try_gpu_present_story`/`try_gpu_readback_clean` 模板辅助（非 `EF_GPU_PRESENTER` 构建仍 no-op；基线 C++ 构建与 Legacy 行为不变）。
- `player_jni.cpp`（+26/-1）：
  - `present()` 的 mailbox 分支给 `compositor.present` 增加 `gpu_submit` lambda（`p.surface->submit` 内调 `try_gpu_present_story`，无 surface/窗口不可用返回 false → 自动回退软件路径）。
  - `saveThumbnail`：当 `ready && !title && static_title 为空 && needs_message_plane && !needs_redraw` 时优先 `try_gpu_readback_clean`（GPU RTT 读回生成缩略图），失败/其它条件回退原 `p.game->surface()`。

## 2. 验证证据

### 宿主
- `cargo test --locked`：**20 passed**（phase0 4 + phase1 8 + emberfall-gpu 8，含 headless Metal GPU 合成/浮层/读回逐字节对比任务）；`cargo deny check licenses bans sources` 通过。
- C++ 回归：`ctest`（`build/scene-host-debug`）**21/21 通过**（证明 Layers/GameSession/StoryCompositor 改动无回归）。
- 子代理另用临时宿主程序验证 Layers/GameSession/StoryCompositor 的 GPU 路径与软件路径在 clean/display/PC 存图/快照/fallback 下逐字节一致。

### Android 产物
- `cargo ndk -t arm64-v8a -P 26 build --locked --release -p emberfall-android` 成功；`check_jni_exports.py`：185 tyranor + 2 smoke 不变；导出含 `JNI_OnLoad`、`ef_android_wgpu_present/release`、`ef_android_wgpu_present_story`、`ef_android_gpu_readback_clean`；LOAD 对齐 0x4000；无 `libc++_shared.so`。
- APK：`build/tyranor/SystemNNN-Emberfall-0.8.1-rust-p3-arm64.apk` 12,826,264 字节（修正后重建 sha256 `781c1ac9aa94b2811e97d36ab18956b2422c114bff1233669e9c31f3159574d8`）；apksigner v2/v3、`zipalign -P 16 -c 4` 通过；基线与 Phase 2a/2b APK 哈希未变。

### 真机（TB375FC，Android 16，Mali-G615 MC5 / Vulkan）
- 初始化：`adapter="Mali-G615 MC5" backend=Vulkan … configured format=Rgba8Unorm alpha=Inherit present=Fifo extent=1280x720`。
- 开屏（legacy 全帧 GPU 路径）：`frames=300 … failures=0 story_gpu=0 legacy=300 plane_uploads=0 plane_reused=0 readbacks=0`；截图与基线 `baseline-game.png` 在状态栏以下 **5,122,560 像素 0 差异、maxdiff=0**。
- 标题页点击「新的游戏」进入正文后（`story_gpu` 生效）：
  - `frames=600 story_gpu=251 legacy=349 failures=0`；`frames=900 story_gpu=551`；`frames=1200 story_gpu=851 legacy=349 failures=0 plane_uploads=851 readbacks=0`；avg_us 4839→5623（1280×720）。
  - 正文画面正确：场景图层 + 对话窗口 + 中文正文 + 右侧原生按钮（`build/device/phase3-story.png` / `phase3-story2.png`），无 FATAL，进程存活。
  - `plane_uploads == story_gpu` 且 `plane_reused=0`：实测 Java 侧每帧推送新的消息平面对象（文字/光标/UI 动画逐帧变化），纹理缓存按身份工作但无同对象复用机会。

## 3. 偏离与备注
- **末槽（slot N-1）**:GPU 快路径仅覆盖「消息平面之后不再绘制末槽」（`draw_last && message_draw_screen_slot_` 为假）的帧；需要在平面后绘制末槽、overlap/装饰端点、非法/非 tight-packed 平面、ui_mode/NativePanel 等帧自动回退原软件合成路径（`story_gpu` 与 `legacy` 计数可在真机日志观察，本轮测试场景未触发末槽后绘制回退）。末槽绘制搬到 GPU 留待 Phase 4 `RenderBackend`。
- **读回路径**：`ef_android_gpu_readback_clean`（RTT → `copy_texture_to_buffer`）已实现并经 host 测试（同一传输代码路径）与真机导出；当前仅 `saveThumbnail` 的受限条件分支走 GPU RTT（真机场景未触发 readbacks>0）。`export_presented_pc_save`、`saveSceneThumbnail`、快照与 `EFFECT_GET`/`commit_screen_capture` 仍用原软件/惰性 CPU 物化（字节一致、按需触发，非每帧成本），未改为 GPU RTT——登记为偏离，可在 Phase 4 统一回读路径。
- **真机正文帧未跨 APK 逐像素对拍**：正文含时间相关动画/逐帧文字平面，无法在两次运行间锁定同一帧；字节一致性由 host 层 GPU-vs-软件对拍程序与 Metal headless 测试保证，开屏静态帧真机 0 差异。
- **性能**：Phase 3 wgpu 侧 CPU 耗时 avg_us≈4.8–5.6 ms（Phase 2b 为 3.8–4.2 ms），增量来自每帧额外上传 3.7 MB 消息平面纹理与第二渲染通道；C++ 侧省去了整帧 CPU `blend_message_plane` 与 floating `display_` 混合。总预算（20 ms/帧@50fps）内，`failures=0`。
- GPU story 路径下 `presented_` 惰性物化：静止/仅平面更新帧无 CPU blend；图层动画帧在新 `prepare` 覆盖前仍会按需物化旧 pending 帧以保持 `presented_surface()`/wipe/快照不变量（ctest 21/21 验证）。

## 4. 下一步（Phase 4）
按计划 §4 Phase 4：`RenderBackend` 接缝（软件 `Layers` 保留为 oracle）→ Rust wgpu 图层/混合/wipe 合成后端（`ef_render_*` vtable）→ 特效家族逐族迁移（整数等价 WGSL + 双后端差分测试）→ 快照兼容（CPU 影子/GPU 回读）与真机性能对比。
