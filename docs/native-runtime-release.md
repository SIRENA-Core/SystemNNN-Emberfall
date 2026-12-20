# SystemNNN-Emberfall 单库发行实施记录

- 日期：2026-12-20
- 方案：单库发行与 TYN 独立拉取，方案 A（独立复制 Fetch 任务）
- 状态：P0 完成；P1–P7 待实施

各阶段按实施顺序追加记录。单库发行以 `SIRENA-Core/SystemNNN-Emberfall` Release 的 `libsystemnnn.so` 为交付物，TYN 按 `gradle/systemnnn.properties` 固定版本下载并校验。

## P0 · 冻结基线与回退点

- Emberfall 核对基线：`fe8dc83`（v0.9.1）
- TYN 核对基线：`813d296e`（1.85，`beta-1.85-1`）；可回退提交即该 HEAD
- 参考基线：`SIRENA-Core/krsdl3-android` `8bd2597`
- JNI 契约快照：[platform/android/verify/systemnnn_jni_contract.json](../platform/android/verify/systemnnn_jni_contract.json)

### 旧库身份与回退

在 TYN 根目录运行旧版校验：

```sh
python3 tools/check-systemnnn-runtime.py
# Verified SystemNNN ARM64 runtime from Emberfall 3e472d79034e7b4c280fbdf54918cd1bfde5d026.
```

| 项目 | 值 |
| --- | --- |
| 旧库路径 | `engine/src/main/jniLibs/arm64-v8a/libsystemnnn.so` |
| 大小 / SHA-256 | 5,848,304 B / `e57fb881e002f8c0b1f5daf1dc63f0f04eaa1ccc2abb9f5995712fe0a6e7c134` |
| 来源记录 | `https://github.com/PorisRora/SystemNNN-Emberfall/tree/3e472d79034e7b4c280fbdf54918cd1bfde5d026`（`engine/src/main/assets/licenses/systemnnn/ffmpeg-source.txt:4-5`） |
| FFmpeg | 8.1.3 静态链接 |
| 对应 Java 版本 | TYN 宿主适配版，对齐 Emberfall 0.8.1 host sources（`e9c58a72`，CHANGELOG `694227a6`） |
| 旧库最后变更 | `95e8d51e`（0.6.23 本地试装打包） |
| 可回退提交 | TYN `813d296e`；仅回退库可用 `95e8d51e` 的受跟踪 `.so` 与 provenance 文档 |

旧库判定为 **C++ baseline（非 Rust）**：`.comment` 仅含 NDK clang 19 标识，动态符号含 Itanium C++ 名（`_ZN3nnn*`、`_ZN9emberfall*`）与 `libc++abi`/`std::bad_alloc` 字符串；NEEDED 仅 `libm/libandroid/libjnigraphics/liblog/libdl/libc`；无 `JNI_OnLoad`、`ef_legacy_*`、wgpu 或 rustc 标记。旧库导出 195 个 JNI 符号，覆盖 TYN 全部 186 条声明，另有 `open`、`openWithRuntime` 与 7 个遗留符号。旧库对应源码构建哈希无法在本地逐字节复现（待确认，不阻塞迁移）。

### JNI 契约核对

用 `javac -h`/`javap -p -s -constants` 对两侧 `NativeGame`、`NativeUiPreview`、`MoviePlayback` 提取类名、全部静态 native 方法描述符及静态字段，写入上表 JSON 快照。

| 类 | TYN 静态 native | Emberfall 0.9.1 静态 native |
| --- | ---: | ---: |
| `NativeGame` | 158 | 162 |
| `NativeUiPreview` | 20 | 22 |
| `MoviePlayback` | 8 | 8 |
| 合计 | **186** | **192** |

- 两侧共有的 186 条声明名称与 JVM 描述符逐项一致，无同名参数/返回类型差异；静态常量值一致（TYN 额外有 `private static boolean loaded`）。
- Emberfall 多出的 6 个方法均为 **可选新增**，TYN 1.85 旧 Java 从不调用：

| 方法 | JVM 描述符 | 原生实现 | TYN 不调用时的行为 |
| --- | --- | --- | --- |
| `NativeGame.open` | `([BI)J` | C++ `player_jni.cpp:380` / Rust trampoline | TYN 走既有 `openWithOptions`，行为一致 |
| `NativeGame.openWithRuntime` | `([BIJ)J` | `player_jni.cpp:384` / Rust trampoline | 同上 |
| `NativeGame.deferTickPresentation` | `(JZ)V` | `player_jni.cpp:488` / Rust trampoline | 默认 `false`，tick 仍同步呈现 |
| `NativeGame.presentScheduledFrame` | `(J)J` | `player_jni.cpp:491` / Rust trampoline | 不被调用 |
| `NativeUiPreview.stepOnly` | `(JIIZZIZ)I` | `ui_preview_jni.cpp:482` / Rust trampoline | TYN 只调用 `tick` |
| `NativeUiPreview.presentFrame` | `(J)Z` | `ui_preview_jni.cpp:485` / Rust trampoline | 不被调用 |

- 反向 Java 回调：`GameResourcePaths.encodeFilename([B)[B`（静态）是原生必须回调的宿主成员，TYN 与 Emberfall 均存在且同签名。`tickStory` 的实例回调 `captureOverlapSource` 只在读取非 null host 时绑定，当前调用点全部传 `null`，不触发。原生不通过 `RegisterNatives`/字段访问依赖静态字段或 `TynModuleSettings`、`FrameRateLimit` 等新类。
- C++ baseline 199 个 JNI 导出（192 声明 + 7 遗留）逐方法参数/返回原型核对一致；Rust trampoline 导出 192 个，覆盖 TYN 全部 186 个符号（缺失 0），且每个 trampoline 均转发到同名 legacy C++ JNI。

需在真机回归中确认的语义差异（非 JNI 名或签名破坏）：

1. `presentedPlaneKey` 从 6 int 变为 8 int（追加提交时间戳低/高 32 位），未提交/无 surface 时返回全 0；TYN `DialogueLayout.java` 只读前 5/6 项并容忍更长数组，带超时兜底。
2. `debugSnapshot` 返回数组由 4 项增至 5 项（新增呈现统计），TYN 只读 0..3。
3. 0.9.1 原生内核的呈现/渲染行为变化（含 GPU/wgpu 候选）不属于 JNI 契约变化，需由设备验收覆盖。

### 首发候选后端与宿主兼容边界

- **首发候选后端：C++ baseline**（`--native cxx`），静态 FFmpeg 8.1.3，`arm64-v8a` / API 26 单库。理由：旧库已知在该宿主上可用的实现就是 C++ 单库；Rust/wgpu 候选保留在独立构建入口，按“构建链迁移与内核升级分开验收”另行验证，不在首发 Release 中混入。
- **宿主兼容边界**：TYN `813d296e`（1.85）的 186 条静态 native 契约；新增 6 方法可选；不需要修改 TYN 的 Java 源码即可消费新单库。若后续将 Rust/wgpu 作为默认内核，需先完成上述语义差异的真机回归。

### 可重复测试场景与旧版结果

真机环境：MAA-AN10（Android 17 / API 37，arm64-v8a），TYN `com.tyranor.next` 1.85（debug，versionCode 1085000）在线；唯一 SystemNNN 样本 `/sdcard/galgame/DeadEndAegis [zh]`（2.3 GB，`spt/sys.spt` 标记）。

| 场景 | 重复步骤 | 旧版结果（P0） |
| --- | --- | --- |
| 存档保护 | `adb pull` 整份 `sav/` 与 `init/emberfall-system.cfg` 到 `build/device/p0-baseline/` 并记录 SHA-256 | 7 个 sav 文件 + cfg 已备份；启动前后逐文件 SHA-256 一致 |
| 启动 → 标题 | TYN 书架搜索 `DeadEnd` → 点游戏卡片播放键 → 按提示推进开场 → 标题 | 通过：`build/device/p0-baseline/baseline-01..03.png`；`:systemnnn` 进程存活 |
| 新游戏 → 画面/中文对白 | 标题点「新的游戏」→ 点击推进 | 通过：`baseline-04..05.png`，中文正文、字形与黑底布局正常 |
| 视频 | 需已解锁影片存档；当前样本无解锁视频 | **未执行（P7 设备回归项）** |
| 手动存读档 | 系统菜单存档到空槽 → 读取（当前 `sav` 无 `dataN.sav`，测试需新建后恢复） | **未执行（P7 设备回归项）** |
| 原生快照校验 | 导入/导出 ZIP 走 `:systemnnn_validator` 校验路径 | **未执行（P7 设备回归项）** |
| 退出/重启 | 返回标题退出 → 重启进程复查存档 | **未执行（P7 设备回归项）** |

现有自动测试边界：TYN `androidTest` 覆盖按钮触控、文本平面失效、启动 Intent 契约与 ZIP/副本校验，不覆盖视频、真实槽位读档或原生快照；Emberfall 的 JVM/主机测试覆盖存档与影片延续逻辑，不能替代真机游戏样本验收。本轮以 P0 真机截图与 P7 完整设备矩阵分别记录自动化与设备证据。

匿名下载检查：无 token `curl -sIL https://github.com/SIRENA-Core/SystemNNN-Emberfall` 返回 HTTP 200（公共仓库）；v0.9.1 已发布附件匿名 `302 → 200`（`SystemNNN-Emberfall-0.9.1-arm64.apk`，12,313,975 B）。仓库当前无 `release` environment，由 P3 工作流首次运行时创建；后续 `releases/download/{tag}/libsystemnnn.so` 可匿名获取的前提是发布任务上传该附件。

**通过结论**：旧库可复测、可恢复（备份与回退提交已记录）；首发候选后端与 TYN 1.85 宿主兼容边界已明确；未验证项转入 P7 设备验收清单。
