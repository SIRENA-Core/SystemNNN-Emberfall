# Phase 5 实施记录：Android 全功能收口（TYN 导出 / 许可 / 文档 / 回归）

- 日期：2026-12-17
- 状态：完成并通过主会话真机抽查
- 对应计划：`docs/rust-wgpu-migration-plan.md` Phase 5（D10 收口）
- 提交：见本文件所在提交

## 1. 完成内容

### 1.1 legacy JNI 收口（D10 核对）
- `ui_preview_jni`/`movie_jni`、面板类入口与存档相关 JNI（`saveLayoutConfig`/`setChartStorage`/`readState`/`galleryState` 等）继续由 legacy C++ 实现经 Rust 薄跳板转发（185 个 Java 声明 + 2 smoke 不变）；本轮未改变输出字节语义。存档文件落盘仍由 Java 负责，Rust/native 只产出与消费字节。

### 1.2 `package_tyn.py` 适配
- `PUBLIC_ROOTS` 纳入 Rust 工作区与文档：`Cargo.toml`、`Cargo.lock`、`crates`、`.cargo`、`docs`、`rust-toolchain.toml`、`deny.toml`；导出 source 已实测包含 `.cargo/config.toml`、`.gitignore`、`.gitattributes`、`Cargo.toml/lock`、`crates`、`docs` 等，不含 build/target。
- SDK/JDK/build-tools/android.jar 探测参数化（复用 `build_player.py` 的探测函数；POSIX 原生、Windows 保留回退）；新增 `--apk PATH`（默认保持原路径行为）。
- 实测 `python3 platform/android/package_tyn.py --layout split --apk build/tyranor/SystemNNN-Emberfall-0.8.1-rust-p4-arm64.apk` 成功：产出 `build/tyranor/SystemNNN-Emberfall-0.8.1-split-so-tyn-integration(.zip，28,694,414 B)`；overlay 为 `libsystemnnn.so` + 5 个 FFmpeg `.so`（AArch64 校验）、`check_java` 编译通过、licenses 与 APK 内一致。
- 未实测 `--layout single`：当前无 static FFmpeg 的 Rust APK（build.rs 尚未支持链接 FFmpeg `.a` 归档），登记为遗留项。

### 1.3 Rust 依赖许可与打包
- 新增 `platform/android/gen_rust_licenses.py`：基于 `cargo metadata --locked` + 本地 registry 源码收集依赖清单与许可文本，去重生成 `rust-licenses.txt`（165 个第三方 crate、101 份去重文本、376,536 B；含 wgpu/naga/wgpu-core/wgpu-hal 等 Apache/MIT 全文；18 个 crate 本地无 LICENSE 文件时保留 crates.io 许可表达式与仓库地址并警告）。
- `build_player.py` 在 cxx/rust 两种模式打包时强制生成并嵌入 `assets/licenses/rust-licenses.txt`；更新 `emberfall-source.txt` 文案（Rust 胶水层与 wgpu 渲染同为 Emberfall 自有 GPL-2.0-only 代码）。
- `THIRD_PARTY_NOTICES.md` 新增 Rust 依赖声明小节（运行/宿主/构建/测试/可选/其他平台分类、165 crate 表、再生成命令与许可说明）。
- `cargo deny check licenses bans sources` 保持通过。

### 1.4 文档同步
- `platform/android/BUILDING.md`：补充 macOS/Linux 原生构建（Rust 1.96 + cargo-ndk、SDK/NDK/JDK、签名环境变量、`--native rust` 与 C++ 基线命令、FFmpeg 本地 NDK 编译与 sha256、`cargo test`/`ctest`/`package_tyn --apk`、Windows/WSL 发布链保留说明）。
- `platform/android/tyn/README.md`：说明 source 含 Rust 工作区与 docs、Rust 构建/导出命令、许可再生成。
- `README.md` 第 11 行：说明 C++ 内核 + Rust 胶水层 + wgpu 渲染（失败回退软件路径）。
- `platform/android/README.md`：补充当前 native 栈（Rust cdylib、JNI 符号表不变、wgpu 呈现/合成与回退、许可声明指向）。

## 2. 验证证据

### JVM 回归（macOS 宿主，JDK 17 + android-36 jar；复用 `platform/scene/CMakeLists.txt` 的编译/运行方式）
- `MovieContinuationTest`（daily check）：PASS 3 项 lifecycle cases；`MessagePlaneTokenTest` PASS 5；`PcSaveInteropTest` PASS 89；`ChartViewTest`、`DialogueLayoutTest` PASS 109、`DialogueMarkupTest`、`GalleryCatalogTest` PASS 43、`GameConfigTest` PASS 172、`GameSaveTest` PASS 511、`GameTextDecoderTest` PASS 48、`GameStoryControlsTest` PASS 86、`PcSystemSaveTest`（可运行部分）PASS；无失败。
- `TextCodecTest` 跳过：缺少 `research/emberfall-platform/text-tunnel/reference-indices.txt` 样本；部分真实样本段因缺《鏖殺ノ乙女》/MNG/uif 未执行（如实登记）。
- 主会话复核：`MovieContinuationTest` PASS 3、`MessagePlaneTokenTest` PASS 5、`PcSaveInteropTest` PASS 89 重跑通过。

### 构建与产物
- `cargo test --locked` 31 项全绿；`cargo deny` 通过；三脚本 `py_compile` 通过。
- 新 APK：`build/tyranor/SystemNNN-Emberfall-0.8.1-rust-p5-arm64.apk` **12,908,263 B**，sha256 `dfe323b4d6fb086e25836c663f5bfcd91a8114b148a9e5687f601ef89f2f9bc8`；含 `assets/licenses/rust-licenses.txt` 与原有全部许可文件；`lib/arm64-v8a` 6 个 `.so`；apksigner/zipalign 通过。包内 strip 后 `libsystemnnn.so` 8,289,264 B。
- 旧 APK 哈希未变（基线 `60042aa3…09d47`、p4 `b77eea0e…9842`）。

### 真机抽查（TB375FC，Android 16）
- p5 APK 同签名覆盖升级安装成功（`adb install -r`）。
- 启动 → 开场说明 → 标题 → 《新的游戏》→ 正文对白正常；点击右下 **QS（快速存档）** 显示「进行快速存档」提示；点击 **Sys** 打开系统菜单（存档/读取/环境设定/文本记录/隐藏对话框/文本Skip/自动模式/回到游戏/结束游戏，动态背景正常）；进入 **环境设定**（音效/画面·文本/彩蛋分类、滑条、角色音量网格、阅读字号入口）后返回，继续剧情正常推进；进程存活、logcat 无 FATAL。
- 截图：`build/device/phase5-quicksave.png`、`phase5-sysmenu.png`、`phase5-settings.png`、`phase5-backlog.png`（backlog 点击坐标回到游戏，正文继续）。

## 3. 偏离与未覆盖
- `--layout single` / static FFmpeg 的 Rust APK 未构建验证（需要 build.rs 静态归档链接 + `--movie-codec-linkage static` 全链适配）；split 导出已实测。
- 完整真机矩阵（影片播放/跳过、鉴赏 CG/回想/音乐/影片、流程图、小游戏、背包/商店、读取/覆盖确认、旧输入日志回放、API 26 多设备）未逐项自动化；本轮覆盖启动/正文/快存/系统菜单/环境设定/返回剧情，其余由既有 JVM 测试与既有回归网覆盖，登记为后续设备走查项。
- Windows/WSL 发布链保留但未在本机回归。
- v1–18 旧版快照样本仍不在仓库（Phase 1 已登记）。

## 4. 下一步（Phase 6）
按计划 §4 Phase 6：桌面宿主（`emberfall-desktop` winit 0.30 + wgpu 31；`emberfall-audio` cpal 拉取 PCM；`emberfall-text` 用 cosmic-text + swash 渲染文字平面）实现剧情回放；macOS 本机验证后补 Linux/Windows 构建。Phase 7（可选）桌面菜单/鉴赏 UI 与是否全 Rust 会话层按计划排在最后。
