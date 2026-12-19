# Phase 8 实施记录：Android 正式替代验收矩阵（基线走查）与剩余特效族迁移第一批

- 日期：2026-12-17
- 状态：**进行中（第一批完成）**——真机验收矩阵基线走查（p5 APK）完成；特效族 GPU 迁移两批（52/9/65/61 + blur 77/125/126）完成；含两批改动的新 APK `-rust-p8` 已构建并在真机同签名安装验证；剩余矩阵项与后续特效族/打包形态见 §5。
- 对应计划：`docs/rust-wgpu-migration-plan.md` Phase 8
- 提交：计划 `aa6d934`；特效批 1 `4f55884`；特效批 2 `8d84f8d`；本文件见本提交

## 1. 真机验收矩阵基线走查（p5 APK，TB375FC / Android 16 / HA2DY81R）

由子代理 `p8-device-walkthrough` 以 adb 驱动真实游戏 `DeadEndAegis [zh]` 完成，截图存 `build/device/phase8-*.png`（45 张，未跟踪）。冷启动需走 TYN 协议 intent（`am start -n com.tyranor.runtime.systemnnn.rendertrial/com.tyranor.runtime.systemnnn.PlayerActivity -a com.tyranor.runtime.action.LAUNCH --es 'com.tyranor.runtime.extra.FOLDER_PATH' '/sdcard/galgame/…/DeadEndAegis [zh]'`）。

| 项目 | 结果 | 关键证据 |
|---|---|---|
| 启动→开场→标题 | 通过 | `phase8-02-opening.png`、`phase8-03-title.png`；`Title DeadEndAegis [zh] buttons=7` |
| 标题·读取 | 通过 | `phase8-title-load.png`（快速存档 + 空槽分页 1/10） |
| 标题·鉴赏 | 部分通过 | 菜单 `phase8-gallery-menu.png`；CG 网格/查看器（仅 CG1 解锁，`phase8-gallery-cg*.png`）；场景回想 `phase8-gallery-scene*.png`（24 条全未解锁，无法回放）；音乐 `phase8-gallery-music*.png`（曲 12 播放、频谱活动）；影片列表 `phase8-gallery-movie.png`（唯一条目未解锁，阻塞） |
| 标题·流程图 | 阻塞 | 标题/系统菜单无入口，需脚本触发 Modal.SELECT_CHART，早期流程未触发 |
| 标题·环境设定 | 通过 | `phase8-title-settings-p1/p2/p3.png`（音效 7 滑条+6 角色音量、画面·文本、彩蛋）；`phase8-settings-fontsize.png`（60/85/100/115、恢复默认、完成）；总音量开关切关再恢复 |
| 标题·退出/返回 | 通过 | 各页返回正常；`phase8-title-exit.png` 退至桌面、进程存活 |
| 新游戏→正文 | 通过 | `phase8-newgame-01.png`、`phase8-story-1/2.png`、`phase8-story-character.png`（中文、姓名框、CG、立绘正常） |
| Sys 菜单全部项 | 通过 | 存档写入空槽 02（`phase8-save-page.png`、`phase8-save-done.png`，生成 `data1.sav` 470,768 B、未动 `data0.sav`）；读取显示新档并读回（`phase8-load*.png`）；环境设定（`phase8-sysmenu-settings.png`）；文本记录（`phase8-backlog.png`）；隐藏对话框（`phase8-hide-dialogue.png`）；TextSkip（`skip: on`）；自动模式（`phase8-auto-on.png`）；回到游戏；结束游戏确认（`phase8-exit-confirm.png` 反对回剧情/同意回标题 `phase8-exit-agree-title.png`） |
| 影片播放 | 阻塞 | 唯一条目「オープニングムービー」未解锁；日志 `Startup movie disabled by game variable`、`Startup codec check result=4`；全程无 `codecerror` |
| 小游戏/背包/商店 | 阻塞 | 标题 7 按钮无此入口（`TitleMenu.addMiniGame` 未配置），前 80 行剧情无触发 |
| 自动推进长跑 | 通过 | 3 分 13 秒（line 16→80，word 1780→5442），`phase8-autorun-start/mid/end.png`；pid 23053 全程存活 |
| 日志/GPU | 通过 | 见下 |

GPU/日志摘录（EmberfallGpu）：
- 初始化 `adapter="Mali-G615 MC5" backend=Vulkan device_type=IntegratedGpu`，`format=Rgba8Unorm present=Fifo extent=1280x720`。
- 标题：`frames=900 avg_us=4161 failures=0 story_gpu=0 legacy=900`。
- 正文长跑末（line 80，frames=34800）：`story_gpu=28493 legacy=6307 scene_gpu=13445 scene_legacy=15048 layer_ops=27142 failures=0 avg_us=4784`；退出释放 `total_frames=37588 story_gpu=30436 legacy=7152 scene_gpu=15152 scene_legacy=15284 layer_uploads=20 layer_reused=29315 failures=0`（`scene_legacy` 占场景帧 50.2%；line 80 时点 15048/(13445+15048)=52.8%）。
- 存活/内存：pid 23053 全程不变；长跑前 Native Heap Pss 285,405 KB → 后 322,105 KB（+约 36 MB/3 分钟）；退出后 TOTAL PSS 341,147 KB。
- `logcat`：`FATAL EXCEPTION|ANR in` 计数 0，`codecerror` 0，`libsystemnnn` 仅加载行；仅有非致命 `StoryCompositor fallback: UI plane key … not ready after 2 skipped ticks`（切句瞬间 1–2 次）。

## 2. 剩余特效族迁移：调研与两批实现

只读调研 `p8-effects-research` 结论：77/125/126 为 `effects::known` 的 blur 家族（effects.cpp:1242-1398），9/52/61/65 为 `layers.cpp` 基础 known 集（layers.cpp:231-236,368-408，52 为普通 picture，count==D 后 advance 转 0）；候选无专属 advance 状态与随机上传需求（blur_size 已在 C++ 算成整数）；建议先做零协议改动的 52/9/65/61，再做需新 op kind 的 77/125/126。

### 2.1 第一批：52 / 9 / 65 / 61（复用 PICTURE op，提交 `4f55884`）
- `platform/render/src/layers.cpp`：`emit_gpu_scene_ops` 将 52 并入通用 picture 分支（`opacity=100/add=0/use_alpha=!opaque`）；新增 9/61/65 共用前置（`!l.texture` 不产 op、`destination/source` 预处理、`use_alpha&&!l.opaque`）并逐式复用 CPU `draw()` 的辅助函数 `curve/mix/extent/phase/movement_offset/scale_about/arg/duration_of` 实现裁剪/淡入淡出/缩放/位移/add；`emit_picture` 保持 `percent<=0` 跳过、`<100` 截断、`>100` 钳制 100，与 CPU `picture()` 一致。
- `platform/render/tests/render_tests.cpp`：新增 `replay_gpu_scene`（用 `effects::paint` 按 emitted ops 在 CPU 重放并与 `scene_surface()` 逐字节比对）及 52/9/65/61 典型参数、默认值、裁剪、no-op、`!l.texture`、`effects::known` 回退用例。
- 验证：ctest 21/21（render-behavior 断言 259,387+）；cargo test 全绿；主会话复核 ctest/cargo 通过。

### 2.2 第二批：77 / 125 / 126 blur 家族（提交 `8d84f8d`）
- 协议（不升 ABI、不改 128 字节布局）：`platform/ffi/emberfall_render_backend.h` 新增 `EF_RENDER_OP_BLUR=3`（77）、`EF_RENDER_OP_BLUR_MASK=4`（125/126）；复用字段 `opacity=kx`、`color[0]=ky`、`alpha=flags`（bit0=background(126)、bit1=repeat_bottom(仅 125)）；`EF_RENDER_BACKEND_ABI=1` 与 `sizeof/offset` 断言未变，Rust `EfRenderLayerOp` 为手写 repr(C) 无需重生成绑定。
- C++ 发射：`effects::blur_size` 导出（effects.hpp:86，effects.cpp:3552）；`GpuLayerOp` 增 `kernel_x/kernel_y/flags`；`gpu_present.hpp` 映射；`layers.cpp` 新增 `gpu_blur_safe`（769）与 `emit_blur_family`（929），在 `effects::known` 拦截前特判 77/125/126（其余 effects::known 仍回退）；按 effects.cpp 源码判定早退/覆盖条件/`(1,1)` 分支/裁剪区/repeat_bottom；`prepare_gpu_story` 为模糊族保留 `effect_state` 隔离副本（1243-1252）以维持随机 seed 与 126 缓存不变量。
- Rust 实现：`crates/emberfall-gpu/src/layer_compose.rs` 新增 CPU 参考 `cpu_apply_blur`（347）/`cpu_apply_blur_mask`（529）、`blur_math_safe`（818）、`validate_ops` kind 3/4（1068/1118）、WGSL `fs_blur`（1375）/`fs_blur_mask`（1443）与 pipeline（1764/1771）；全整数像素运算、content 外取 0、77 的 `(((sum>>1)*div)>>16)<<1`、126 的 `min(32767,32768/sum3)`（忽略 alpha 覆盖）、125 的 alpha/scaled/混合与 repeat_bottom 行折叠、`(1,1)` 的 `normal_picture(alpha=!bg)` 分支；复用现有 ping-pong 场景纹理，无新导出函数。
- 测试：`emberfall-gpu` 新增 4 项（77 内核/裁剪/链、125/126 分支与 repeat/顶部裁剪、40 轮随机参数链、非法 op 拒绝）→ 25 passed；C++ `render_tests.cpp` 新增 `gpu_blur_scene_tests` 覆盖发射字段/`(1,1)`/偶数取整与乘积调整/content 偏移/负 dst/无纹理/125 无 mask/原子回退/repeat 标志，并用重放解释器逐字节对拍。
- 只读审查 `p8-effects-review`（相对 `4f55884`）：**无阻断/需修复项**；11 项核对无问题（C++ 发射与 effects.cpp 逐式一致、Rust 参考与 WGSL 一致、emit 与 validate 一致、ABI 未变、effect_state 隔离不改快照不变量、测试可信）；可后续改进：125 `(1,1)&&!has_mask` 色键分支与 125/126 模糊路径要求 `content` 覆盖/位于纹理画布（协议缺纹理画布尺寸，超出时发射器原子回退 CPU，结果正确）、77 大核采样性能风险、C++ 小覆盖缺口（125 顶部裁剪、`fill_render_layer_op` 字段映射）。主会话已修复随机测试 `cy=0` 健壮性（`layer_compose.rs`）。

## 3. 新 APK `-rust-p8` 构建与真机验证

- 产物：`build/tyranor/SystemNNN-Emberfall-0.8.1-rust-p8-arm64.apk`，**12,957,415 B**，sha256 `a6e09b0db052382e3b1ab9b9dda0304eed033b0cc17417b574a8b7a970dd4e58`；apksigner v2/v3 通过；`zipalign -P 16 -c 4` 通过；`lib/arm64-v8a` 为 `libsystemnnn.so`（8,310,112 B）+ 5 个 FFmpeg `.so`；含 `assets/licenses/rust-licenses.txt`（649,473 B）；未覆盖基线/p3/p4/p5 APK。
- 同签名覆盖安装：`adb -s HA2DY81R install -r …-rust-p8-arm64.apk` 成功（`lastUpdateTime 13:28:54`，保留既有存档数据）。
- 真机走通（主会话）：TYN intent 启动 → 开场 → 标题（`buttons=7`、`present frames=600 failures=0 story_gpu=0 legacy=600`）→ 点击「新的游戏」→ 正文推进至 **line 82**（`script=spt/dea_00_00.spt line=82 word=4890 speaker=美乃梨`），截图 `phase8-p8apk-title.png`、`phase8-p8apk-story1.png`、`phase8-p8apk-story-progress.png`、`phase8-p8apk-story-progress2.png`（标题、中文对白、立绘/CG 正常）。
- GPU 统计（frames=7800，line 82）：`story_gpu=5002 legacy=2798 scene_gpu=3189 scene_legacy=1813 layer_ops=5629 layer_uploads=18 layer_reused=4485 failures=0 avg_us=4196`；无 `FATAL EXCEPTION/ANR`，pid 29906 存活。
- 与 p5 基线对比（同游戏、近似剧情位置；交互方式不同：基线 Auto 3 分钟 vs 本次 tap 推进，仅作方向性对比）：`scene_legacy` 占场景帧由基线 **52.8%**（line 80：15048/(13445+15048)，全程 50.2%）降至 **36.2%**（1813/(3189+1813)）；`avg_us` 约 4.2ms（基线 4.7ms）；`failures=0`。
- 内存观察：本次 line 38 时 TOTAL PSS 513,025 KB → line 82 时 682,978 KB（Native Heap Pss 约 258 MB；基线退出后 TOTAL PSS 341,147 KB）。测量时点与路径不同（快速 tap 加载大量 CG/资源 vs 基线长跑/退出），登记为后续长跑内存观察项。

## 4. 门禁汇总
- `cargo test --locked`：**75 passed / 0 failed**（phase0 4、phase1 8、emberfall-audio 6、emberfall-desktop 15、emberfall-gpu 25、emberfall-text 16、real_game 1；较 Phase 7 的 71 增加 gpu 4 项）。
- C++ `ctest --test-dir build/scene-host-debug`：**21/21**（render-behavior 通过，约 259.5k 断言）。
- `cargo deny check licenses bans sources`：bans ok / licenses ok / sources ok。
- 只读审查 `p8-effects-review`：无阻断/需修复项。

## 5. 偏离、未覆盖与后续
- **真机矩阵未覆盖项**（p5 基线走查阻塞/未到）：影片鉴赏（未解锁，无法验证播放与 `codecerror` 分支）、场景回想（全未解锁）、流程图 chart（早期流程未触发）、小游戏/背包/商店（无入口/未到进度）、QuickLoad 与存档覆盖确认、5–10 分钟长跑（本次 3 分钟）、API 26 设备/模拟器、TYN `split` 导出包实机启动。后续需推进存档至相应进度或在后续章节覆盖。
- **剩余特效族未迁移**：77/125/126 之外的 `effects::known` 家族（如 13/20/76 等）、9/61/65 之外的整屏/几何/粒子/自读目标（RTT）类、96 种 wipe、末槽激活/backdrop/saved_/overlap 链、100 shift_screen；这些仍 100% 原子回退软件 `Layers`。
- **blur 限制**：协议未携带纹理画布尺寸，125 `(1,1)&&!has_mask` 色键分支仅在 content 覆盖整画布时 GPU 化，125/126 模糊路径要求 content 位于纹理画布内，否则发射器原子回退 CPU（结果正确）；77 大核（kx·ky=256）每像素最多 256 次采样，真机大核动画帧需观察 `avg_us` 尖峰，必要时后续按族优化（不建议拆分 pass 破坏单次舍入等价）。
- **打包**：`--layout single` / static FFmpeg 的 Rust APK 仍未实现；Windows/WSL 发布链未回归；新 APK 未跑 `package_tyn.py --apk` 导出。
- **审查后续项**（非阻塞）：`cpu_apply_blur` 参考顺序/注释、显式 canvas 尺寸前提说明、C++ 增测 125 顶部裁剪与 `fill_render_layer_op` 字段映射。
- **内存**：新 APK 真机快速推进到 line 82 时 TOTAL PSS 682,978 KB（基线退出后 341,147 KB，时点不同），后续长跑需记录峰值并排查是否受大核 blur 临时纹理/资源缓存影响。

## 6. 收尾
Phase 8 第一批完成：p5 真机验收矩阵基线走查、特效 52/9/65/61 与 77/125/126 两批 GPU 迁移（门禁与只读审查通过）、首批新 APK `-rust-p8` 真机同签名安装验证（`failures=0`、`scene_legacy` 方向性下降）。Phase 8 剩余项（完整真机矩阵、更多特效族、单包/发布链收尾）按计划后续继续。

## 7. Android 剧情渲染与手动推进复测（2026-12-19）

本节是独立版 Rust 构建的本地结果。第 5 节记录的是前一批进度。Android 默认构建仍为 C++，启用 GPU 时指定 `--native rust`，引擎代码基于 `4aa91a6`。

- 逐字显示时点击补完当前句。下一次推进请求和当前句、窗口绑定，收到完整文本的实际提交及 TextureView 消费确认后只执行一次。切窗口、读档和离开剧情会清除旧的请求。时钟异常时等待重绘后的纹理回调。
- 启用图层效果、96 种 wipe、无文字的 DRAW、长文本背景、末槽特效与已保存画面的合成。浮动控件不写入干净画面。普通 GET 抓本层截止的场景，末槽 GET 包含当帧对白。转场起图与缩略图只采用成功提交的状态。新指令协议使用 ABI 2，保留 ABI 1 的独立导出。
- C++ 继续管理脚本和动画状态，并为 105、140 等提供精确坐标或权重。Java 负责文本光栅化。同一遍绘制中 GET 后立即读回、特殊裁剪、超限输入和不支持所需能力的设备会走软件路径。通用回退不依赖游戏名称。
- 主机通过 22 项 CTest、独立运行的 221 项场景测试，Rust GPU 包通过 32 项测试。使用软件 Vulkan 和项目 C++ 渲染器对照，96 种转场 672 组、103 个已登记的特效编号相关场景 288 组，样本 RGB 字节相同。
- MuMu 6.8.14.0、Android 15、NVIDIA Vulkan。在 11 套本地安装（10 部游戏，《死终》简繁分别计算）中，各从新游戏进入正文。共 197 条记录的脚本路径、行号、指令位置与基线一致。剧情 GPU 合成中的 CPU 预绘帧从基线的 8,309 / 15,659 降到 0 / 11,292。另有 2,808 帧整图上传。统计按每进程最后一次日志采样，停留时长与输入节奏有差异。没有提交失败或等待推进重绘，104 次 UI 迟到时继续显示上一完整帧。
- 《死终》简体第 1 至 26 句连续触摸时，0.51 秒间隔达到相同位置的点击次数从 44 次变为 41 次，1.5 秒间隔两版均为 27 次。繁体版使用原生 QS、QL 验证快存读回，脚本指令位置 533 → 734 → 533，随后推进到 544。快存和读回后的场景、对白采样区 RGB 相同。
- 本次未覆盖 Android 真机、GLES 实机降级、TYN 集成包及全路线。模拟器记录不能用于推断手机帧率或功耗。

在仓库根目录执行以下命令可以复测两个逐像素对照矩阵。先准备支持 wgpu 的设备或软件 Vulkan。未传入两个参考工具路径时，常规 Cargo 测试不会运行 C++ 对照矩阵。

```sh
cmake -S platform/render -B build/gpu-reference -DBUILD_TESTING=ON
cmake --build build/gpu-reference --target emberfall-effect-reference emberfall-wipe-reference
EMBERFALL_EFFECT_REFERENCE="$PWD/build/gpu-reference/emberfall-effect-reference" \
EMBERFALL_WIPE_REFERENCE="$PWD/build/gpu-reference/emberfall-wipe-reference" \
cargo test --locked -p emberfall-gpu --lib -- --nocapture
```
