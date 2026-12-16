# Phase 4 实施记录：RenderBackend 协议与 GPU 图层合成首版

- 日期：2026-12-17
- 状态：完成并通过真机验收（首版受支持特效集合 + 100% 自动回退）
- 对应计划：`docs/rust-wgpu-migration-plan.md` Phase 4（4a 协议接缝 / 4b 图层混合 / 4c 特效家族首版 / 4d 快照兼容）
- 提交：见本文件所在提交

## 1. 完成内容

### 1.1 C ABI 渲染命令协议（`platform/ffi/emberfall_render_backend.h`，125 行）
- `EF_RENDER_BACKEND_ABI 1`；`ef_render_rect`、`ef_render_layer_op`（128 字节/align 8，字段：`kind`、`texture_rgba`、`texture_token`、`texture_width/height`、`has_mask`、`content`、`source`、`destination`、`opacity`、`add[3]`、`use_alpha/color_key/additive`、`color[3]`、`alpha`）。
- 操作类型：`EF_RENDER_OP_PICTURE=1`（Standard picture 混合）、`EF_RENDER_OP_TINT=2`（整屏 tint）。
- 布局由 C `static_assert` 与 Rust `offset_of!` 测试双侧断言一致。

### 1.2 Rust GPU 图层合成（`crates/emberfall-gpu/src/layer_compose.rs`，2178 行）
- 与 C++ `layers.cpp` 完全整数等价：
  - TINT：`out = (dst*(255-a)+color*a+127)/255`（scale=255/rounding=127，a=clamp(alpha,0,255)，a≤0 跳过）；
  - PICTURE：按 `dst` 与画布裁剪；`sx = src.x + ((x-dst.x)*src.width)/dst.width`（整数截断）；content 越界跳过；texel `(sy-content.y, sx-content.x)`；`color_key` 比对纹理首像素；`a=((use_alpha?srcA:255)*opacity+50)/100`；`value=clamp(src+add)`；`a==255→value` 否则 `(value*a>>8)+(dst*(256-a)>>8)`；alpha 输出 255；`additive` 按 C++ 实现。
- 管线：ping-pong `Rgba8Unorm` 场景纹理，首 pass 清不透明黑；每 op 一个全屏 pass；纹理按 `(token,w,h)` 缓存（状态级单调 token 防指针 ABA，上限 64 项/64 MiB；窗口/尺寸变化清理）。
- `presenter.rs`：新增 `ef_android_wgpu_present_story_ops(window, width, height, ops, op_count, plane_rgba, has_plane, floating_rgba, plane_revision)`：ops→scene texture → clean=scene⊕plane → display=clean⊕floating → swapchain；clean 留存供 `ef_android_gpu_readback_clean`；失败返回 0 回退。既有 `ef_android_wgpu_present`、`ef_android_wgpu_present_story` 保留。
- 日志周期行追加：`scene_gpu= scene_legacy= layer_ops= layer_uploads= layer_reused=`。

### 1.3 C++ GPU 图层切分（`platform/render` + `platform/scene`）
- `Layers::prepare_gpu_story()` 扩展 `GpuStoryView`：`std::vector<GpuLayerOp> ops; bool scene_gpu=false;`。
  - 仅当 `!draw_last`（末槽未启用）、无 `saved_background_`/`saved_` 依赖、`message_backdrop_` 为空、`!overlapping() && !has_overlap_decoration()`、平面合法、且 **0..last-1 所有启用场景层都能发射为受支持 op** 时启用 `scene_gpu`（ops 先收集到临时 vector，任一不支持则原子丢弃、按原 CPU/Phase 3 路径）。
  - **首版受支持特效**：`54`（整屏 tint）、`0`/`8`（picture + opacity）、`10`/`11`/`17`（picture + tint 淡入淡出/闪烁，含无纹理分支）、加分 `99`、`100`（`arg5!=1`）。参数计算复用 `layers.cpp` 现有 `arg/color/curve/duration_of/extent/destination` 等。
  - 回退清单：`effects::known` 家族（如 77/126/52）、`9/61/65`、`100(arg5==1 shift_screen)`、末槽激活、`saved_`/MAE(1)、effect 2/73/-1/66、`message_backdrop_`（LPrintBG/长图）、overlap/装饰端点、非 tight 平面、未知 effect、异常矩形/纹理尺寸、`pc_thumbnail_without_message` 配置等 → 整帧自动走 Phase 3 CPU 场景或纯软件。
  - GPU scene 状态机：不执行 CPU 场景层绘制，`gpu_scene_unbuilt_=true` 并保存 slots+hidden 快照；`materialize_gpu_pending()` 用快照 `rebuild_story_base(apply_backdrop=false)` + 待物化 plane blend 还原 `presented_`（与 CPU 路径逐字节一致）；`surface()/scene_surface()/save_snapshot/load_snapshot` 等读取/覆盖路径沿用 Phase 3 的 pending 物化守卫；快照序列化逻辑不变（CPU 状态权威）。
- `GameSession::GpuStoryFrame` 增加 `scene_ops / scene_op_count / scene_gpu`；`StoryCompositor::present` 调用签名不变（`gpu_submit(gpu)` 已携带 ops）。
- `platform/android/player/gpu_present.hpp`：`try_gpu_present_story` 按 `gpu.scene_gpu` 选择 `ef_android_wgpu_present_story_ops`（GpuLayerOp 映射为 `ef_render_layer_op`，`texture_token` 为进程级单调 id）或 Phase 3 的 `ef_android_wgpu_present_story`；非 `EF_GPU_PRESENTER` 构建仍为 no-op。
- `crates/emberfall-android/src/lib.rs`：根 crate 包装导出 `ef_android_wgpu_present_story_ops`。

## 2. 验证证据

### 宿主
- `cargo test --locked`：**31 passed**（phase0 4 + phase1 8 + emberfall-gpu 19；新增 11 项 GPU 图层对比测试，约 265 帧 GPU-vs-CPU 逐字节：tint 全 256 通道/多色多 alpha、不透明/裁剪/负坐标/缩放、opacity 1/33/50/99/100/0/-5、add、color_key、additive、多 op/随机链、缓存命中/空 ops/非法 op 拒绝、结构布局断言）。
- `cargo deny check licenses bans sources`：通过。
- C++ 回归：`ctest` **21/21 通过**（CPU 行为零回归）。
- 子代理临时宿主 C++ 差分程序：108 checks 0 failures（支持层组合 + 回退标志 + plane/floating/snapshot/fallback/backdrop/末槽）。
- 真机日志/截图（见下）。

### Android 产物
- release `.so`：11,661,368 字节，sha256 `c603e50c…dc96`；导出 `ef_android_wgpu_present`、`ef_android_wgpu_present_story`、`ef_android_wgpu_present_story_ops`、`ef_android_gpu_readback_clean`、`ef_android_wgpu_release`、`JNI_OnLoad`；JNI 185+2 不变；LOAD 对齐 0x4000。
- APK：`build/tyranor/SystemNNN-Emberfall-0.8.1-rust-p4-arm64.apk` 12,875,416 字节，sha256 `b77eea0e357ba03e2b24ff2bfaf0c6eb0ccad8cd2a1f21d23cc104958d6e9842`；apksigner v2/v3、`zipalign -P 16 -c 4` 通过；基线/p3 APK 未覆盖。

### 真机（TB375FC，Android 16，Mali-G615 MC5 / Vulkan 1.3）
- 初始化：`adapter="Mali-G615 MC5" backend=Vulkan … configured format=Rgba8Unorm alpha=Inherit present=Fifo extent=1280x720`。
- 开屏（legacy 全帧路径）：`frames=300 … story_gpu=0 legacy=300 failures=0`；截图与基线在状态栏以下 **5,122,560 像素 0 差异、maxdiff=0**。
- 进入《新的游戏》正文（GPU 图层合成生效）：
  - `frames=600 story_gpu=246 legacy=354 failures=0 scene_gpu=193 scene_legacy=53 layer_ops=193 layer_uploads=0 layer_reused=0`
  - `frames=1200 story_gpu=768 legacy=432 failures=0 scene_gpu=421 scene_legacy=347 layer_ops=649 layer_uploads=2 layer_reused=454`
  - `frames=1500 story_gpu=1068 legacy=432 failures=0 scene_gpu=721 scene_legacy=347 layer_ops=1249 layer_uploads=2 layer_reused=1054`；avg_us≈3689–4124（1280×720）。
  - 正文截图（`build/device/phase4-story.png`）：CG 场景（effect 0/10/… GPU 图层合成）+ 对话窗 + 中文正文 + 右侧原生按钮正确渲染；无 FATAL，进程存活。

## 3. 偏离与备注
- **特效覆盖为首版子集**：GPU 路径支持基础贴图/纯色/淡入淡出/闪烁家族（54、0/8、10/11/17、99、100-non-shift）；`effects.cpp` 的 103 个可配置编号（如真实剧情出现的 77/126/52）及 9/61/65 仍回退软件合成（`scene_legacy` 计数可观测，本场景 347/1068 story 帧走了 `scene_legacy`）。回退覆盖率 100%（所有不支持/异常/末槽/backdrop/saved_/overlap 均原子回退，不黑屏不崩溃）。
- **`render_tests` 未直接跑 GPU 后端**：现有 `platform/render/tests/render_tests.cpp` 保持原样作为软件 oracle；GPU 图层一致性由 Rust host 的独立 CPU 参考与临时 C++ 108-checks 差分程序验证（未入库为正式双后端差分框架）。
- **动画帧物化成本**：GPU scene 帧若下一帧 continue 且旧 pending 未被消费，覆盖前仍按 Phase 3 规则 CPU 物化（每次快照重建），因此动画场景的 CPU 收益有限；静止/重复 ops 帧（`layer_uploads` 仅 2 次、`layer_reused=1054`）收益明显。
- **快照/PC 存档**：序列化仍以 C++ 为准（GPU scene 帧在 `save_snapshot` 前物化），与 CPU 路径字节一致。
- 性能：Phase 4 真机 avg_us≈3.7–4.1 ms（Phase 3 为 4.8–5.6 ms），`failures=0`；Layer 纹理缓存命中 1054/1056。

## 4. 下一步（Phase 5）
按计划 §4 Phase 5：legacy JNI 收口核对（D10）、`package_tyn.py` 适配（PUBLIC_ROOTS / 单一 cdylib / `check_java` / 路径参数化）、按 Cargo 元数据生成 Rust 依赖许可并同步 APK `assets/licenses` 与 `THIRD_PARTY_NOTICES.md`、同步 BUILDING/tyn/README 文档并保留 Windows/WSL 发布链、全功能真机回归矩阵与 `MovieContinuationTest` 等日常回归。
