# SystemNNN-Emberfall 单库发行实施记录

- 日期：2026-12-20
- 方案：单库发行与 TYN 独立拉取，方案 A（独立复制 Fetch 任务）
- 状态：P0–P3 完成；P4–P7 待实施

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

## P1 · Emberfall 分离原生编译

- 新增 `platform/android/build_runtime.py`：SDK/NDK 探测、FFmpeg 8.1.3 固定摘要校验与准备、CMake/cargo-ndk 编译、Strip 和 NEEDED 依赖检查；`build_player.py` 改为复用这些函数（APK 组装、Java/D8 与签名逻辑仍留在播放器脚本）。
- 独立入口 CLI：`python3 platform/android/build_runtime.py --native {cxx,rust} [--dist DIR]`。`--native` 必填无默认值；单库固定 `static` 链接 FFmpeg，不接受 `shared`。入口不读取 `EMBERFALL_SIGN_*`、不解析播放器 Manifest、不调用 APK 工具。
- FFmpeg 缓存：`build/tyranor/movie-codec-arm64/<sha256>/`，key 由源码摘要、`build_movie_codec.sh` 内容摘要、NDK 路径与 `Pkg.Revision`、ABI、API、链接模式、后端派生；仅 `.emberfall-cache-key` 与所需产物齐全才命中，旧的无 key 目录不复用。
- 构建产物（C++ baseline，无签名环境）：
  - `dist/libsystemnnn.so`：5,999,792 B，SHA-256 `84dd5883b17a88892216c2eb5d9905f40235084c9e2ff3a02007e094b1e875b7`；`dist/` 内仅此一个文件。
  - 未 Strip 排障库：`build/native-runtime/cxx-arm64-static/libsystemnnn.so`（55,462,072 B），不进入 `dist/`。
  - 二次执行 `--native cxx` 命中关键缓存，0.75s 完成，产物哈希不变。
- ELF/依赖/JNI：ELF64 小端、ET_DYN、AArch64；全部 PT_LOAD 对齐 `0x4000`；NEEDED 仅 `libm.so`、`libandroid.so`、`libjnigraphics.so`、`liblog.so`、`libdl.so`、`libc.so`；导出 JNI 199 个 = 契约快照 192 个 + 7 个遗留符号（`compositeScreenLayer`、`copyStoryFrame`、`detectPcSystemSaveVersion`、`pcSystemSaveFormat`、`pcSystemSaveVersions`、`releaseScreenLayer`、`takeScreenLayer`），覆盖旧库全部 195 个符号并新增 4 个 0.9.1 可选方法（`deferTickPresentation`、`presentScheduledFrame`、`stepOnly`、`presentFrame`）。
- 旧路径对照：`build_player.py --native cxx --movie-codec-linkage static` 成功生成静态 APK（`build/native-runtime/p1-player-static.apk`）；从 APK 提取的 `libsystemnnn.so` 与独立产物同大小、同 JNI 符号与 NEEDED、同对齐，仅 Build ID 及关联 20 字节不同（构建目录差异）。`build_player.py --help`、`package_tyn.py` 导入检查通过。
- 实机对照（TYN 1.85 旧宿主 + 新 `dist/libsystemnnn.so`）：先将 TYN 解压缓存中的旧库（SHA-256 `e57fb881…`）备份，再把新库写入 `files/engine_runtime/systemnnn/`；启动后 `/proc/<pid>/maps` 确认加载新库，依次通过启动遮罩→开场提示→标题→「新的游戏」→中文对白与背景画面（截图 `build/device/p1-newlib/01..08*.png`），无崩溃/ANR/UnsatisfiedLinkError；测试后已恢复旧库哈希并确认 `sav` 与 `emberfall-system.cfg` 哈希与 P0 基线一致。
- Rust 候选路径：`--native rust --dist build/native-runtime/rust-dist` 成功（Rust 1.96.0、cargo-ndk 4.1.2、aarch64-linux-android、`--locked`）；产物 11,691,352 B，SHA-256 `0a69dbd1618e116671c4dd242194bb6af9af39d18c3e73b60f40237e011c572b`；NEEDED 同样仅 6 个系统库且 LOAD 对齐 `0x4000`；Java 导出 194 个 = 契约 192 个 + 2 个 smoke shim。仅验证构建链，不进入首发 Release。

## P2 · 产物验证与发行材料

- 新增 `platform/android/verify_runtime.py`（三种模式）：
  - `--library PATH [--ndk PATH]`：检查 ELF64/小端/ET_DYN/AArch64、全部 PT_LOAD 对齐 `0x4000`/`0x10000`、NEEDED 严格等于 6 个系统库（拒绝独立 FFmpeg、`libc++_shared.so`、`libSDL*` 与任何未声明依赖）、JNI 契约 192/192（含 TYN 186/186，允许 7 个遗留符号与 2 个 Rust smoke shim，其他 `Java_*` 拒绝）。
  - `--dist DIR --write-release --backend {cxx,rust} [--test-result TEXT]...`：校验库后按最终字节写 `SHA256SUMS`（单行 `<sha256>  libsystemnnn.so`）与 `runtime.md`；生成前检查许可/源码文件存在，拒绝 dist 多余文件，禁止 runtime.md 泄漏本机绝对路径。
  - `--dist DIR --verify-dist`：不依赖 build 树或 build-info，校验精确三文件白名单、无符号链接、SHA256SUMS、runtime.md 字段/固定链接与本机路径，并重跑全部库检查。
- `build_runtime.py` 追加写 `build/native-runtime/<backend>-arm64-static/build-info.json`（不进 dist）：记录 backend/ABI/API/静态链接/FFmpeg 摘要与缓存 key/NDK 修订/CMake 或 Rust 工具链/source commit/版本/产物字节与摘要。P1 原有 CLI、stdout 与 dist 内容不变。
- `runtime.md` 字段：`Source-Commit`（40 位）、`Version`（0.9.1）、`Backend`、`Platform`、`ABI`、`API`、`Linkage`、`FFmpeg-Version/Source-SHA256/Script-SHA256/Cache-Key`、`NDK-Pkg-Revision`、`Toolchain-Clang/Linker/CMake` 或 `Toolchain-Rustc/CargoNdk`、`Library-Filename/Size/SHA256`、测试结果、复建命令与固定 commit 链接。许可/源码固定链接包含源码树、LICENSE、THIRD_PARTY_NOTICES.md、FFmpeg 8.1.3 codeload 源码与 `COPYING.LGPLv2.1`、`build_movie_codec.sh`、`platform/android/tyn/README.md` 静态重链接说明、zlib/libpng/stb 许可、VNTranslationTools 许可、`gen_rust_licenses.py`。
- 本地验收（C++ baseline 产物）：
  - `python3 platform/android/verify_runtime.py --library dist/libsystemnnn.so`：PASS（ELF/对齐/6 项 NEEDED/192/192 契约；199 Java 导出 = 契约 192 + 7 遗留）。
  - `--dist dist --write-release --backend cxx`：生成 SHA256SUMS 与 runtime.md，`verify-dist` PASS；本地记录工具链 Clang 19.0.0 / LLD 19.0.0 / CMake 4.3.4、NDK 28.0.13004108、缓存 key `e16d5256…4f858d`。本地 `dist` 仅作验证产物（未入库），正式 Release 的 runtime.md 由 P3 工作流在发布 commit 上重新生成。
  - 负向自测 `python3 platform/android/verify/test_verify_runtime.py -v`：**14/14 通过**，覆盖错误 ABI、截断损坏库、缺必需 JNI、二进制内未声明 `Java_com_tyranor_*`、动态 `libavcodec.so`/`libc++_shared.so`/`libSDL2.so`/未声明依赖夹具、篡改 SHA256SUMS、dist 多余文件/符号链接、runtime.md 本机路径泄漏、build-info 往返、Rust 候选 dist。
- 未验证项：GitHub Release 实际上传/匿名下载与 CI 工作流（P3）；视频、手动存读档、快照校验与 Release R8 设备回归（P7）。

## P3 · Emberfall 手动 CI/CD

- 新增 `.github/workflows/native-runtime.yml`（并在 `.gitignore` 顶层白名单放行 `/.github/`）：
  - 仅 `workflow_dispatch`，布尔 `publish` 默认 `false`；顶层与构建/复核任务只读，`publish` 任务限定 `inputs.publish == true && refs/heads/main`、使用 `release` 环境并仅该任务获得 `contents: write`。
  - 构建任务固定 NDK `28.0.13004108`/`BACKEND=cxx`，安装 CMake/JDK 17/Android platform，执行 `platform/scene` CTest（排除依赖私有游戏样本的 `emberfall-android-jvm`）与配置审计、`build_runtime.py --native cxx --dist dist`、验证器自测、`verify_runtime.py --write-release`，校验三项白名单后仅上传 `libsystemnnn.so`、`SHA256SUMS`、`runtime.md` 临时 Artifact。
  - 独立 `verify` 任务重新下载 Artifact，在无构建树目录执行白名单检查与 `verify_runtime.py --dist downloaded --verify-dist`，不重新编译或替换待发布文件。
  - `publish` 任务重新校验下载产物，先检查 Tag 与 Release 均不存在（存在即拒绝覆盖），以完整 `GITHUB_SHA` 为目标提交创建 Release，附件为三项白名单，`runtime.md` 同时作为说明。
- 文档同步：README 改为指向 0.9.1 播放器 APK，并说明 TYN 正式接入使用单库 Release；`BUILDING.md` 增加单库构建/验证/CI 发布流程并把播放器 APK 定位为本地调试入口；`platform/android/tyn/README.md` 改为单库消费契约与构建更新流程，撤下 APK 签名与提取步骤（`package_tyn.py` 标注为历史本地调试）。本地 `platform/scene` CTest 22/22 通过（`emberfall-android-jvm` 需私有游戏样本，计入本地/设备验收）。
- 试跑（`publish=false`）：
  - 首次运行 `50648565700` 因宿主测试包含需私有样本的 `emberfall-android-jvm` 而取消；修正为 `ctest -E emberfall-android-jvm` 并推送 `810a494`。
  - 第二次运行 [50648841488](https://github.com/SIRENA-Core/SystemNNN-Emberfall/actions/runs/50648841488)：build/verify 成功、publish 跳过；`gh release list`/`git ls-remote --tags` 确认未创建该 Tag/Release。
- 正式发布（`publish=true`）：
  - 运行 [50649402042](https://github.com/SIRENA-Core/SystemNNN-Emberfall/actions/runs/50649402042)：build/verify/publish 全部成功，commit `810a494b52de5034072fa41afcb49d3c56300a06`。
  - Tag/Release：[native-arm64-810a494-3](https://github.com/SIRENA-Core/SystemNNN-Emberfall/releases/tag/native-arm64-810a494-3)（目标完整提交 `810a494b52de5034072fa41afcb49d3c56300a06`，非 draft/非 prerelease）；附件恰好 3 项：`libsystemnnn.so`（5,999,608 B）、`SHA256SUMS`（82 B）、`runtime.md`（5,327 B）。
  - 匿名下载 `https://github.com/SIRENA-Core/SystemNNN-Emberfall/releases/download/native-arm64-810a494-3/libsystemnnn.so`：SHA-256 `213c610f5bd0036b8f048801afcb5bd92377bd12b566106e1816b8272ce6cec0`，与 `SHA256SUMS` 及 `runtime.md` 的 `Library-SHA256` 一致；`runtime.md` 记录 `Source-Commit: 810a494b52de5034072fa41afcb49d3c56300a06`、`Version: 0.9.1`、`Backend: cxx`、`Toolchain-CMake: 3.31.6`。
- 未验证项：TYN 按锁拉取/打包/运行时缓存与设备回归（P4–P7）。
