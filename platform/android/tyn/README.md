# SystemNNN-Emberfall · Tyranor-Next 接入

本说明面向维护 Tyranor-Next（TYN）内置 SystemNNN 引擎的开发者。自 0.9.1 起，Emberfall 在 GitHub Release 发布 ARM64 单库 `libsystemnnn.so`，TYN 在 Gradle 构建时按固定版本下载并校验，沿用现有运行库压缩、解压和加载路径。玩家安装 TYN 后可离线启动游戏，无需另装 Emberfall APK。

运行需要 Android 8.0 及以上、ARM64，以及已解压到宿主可读路径的游戏目录。TYN 保留原 Java 包名 `com.tyranor.runtime.systemnnn`、`SystemNnnHost`、`PlayerActivity`、`:systemnnn` 进程与存档协议。TYN 1.85（`813d296e`）的 186 条静态 native 契约与 Emberfall 当前 C++ baseline / Rust 候选的导出名称、参数和返回类型逐项一致；Emberfall 多出的 `open`、`openWithRuntime`、`deferTickPresentation`、`presentScheduledFrame`、`stepOnly`、`presentFrame` 为可选方法，TYN 旧宿主不调用。[契约快照](https://github.com/SIRENA-Core/SystemNNN-Emberfall/blob/main/platform/android/verify/systemnnn_jni_contract.json)

## 发行与消费契约

| 项目 | 约定 |
| --- | --- |
| 发行仓库 | `SIRENA-Core/SystemNNN-Emberfall` |
| 触发 | `.github/workflows/native-runtime.yml`，`workflow_dispatch`，布尔 `publish` 默认 `false`，仅 `main` 可发布 |
| Tag | `native-arm64-${GITHUB_SHA:0:7}-${GITHUB_RUN_NUMBER}`，目标为完整构建提交 |
| Release 附件白名单 | `libsystemnnn.so`、`SHA256SUMS`、`runtime.md` |
| 下载地址 | `https://github.com/SIRENA-Core/SystemNNN-Emberfall/releases/download/{release}/libsystemnnn.so` |
| 版本锁 | `gradle/systemnnn.properties`，仅 `release` 与 `libsystemnnn.so` 两个键 |
| Gradle 任务 | 根项目 `:fetchSystemNnnRuntime`，每次执行校验本地摘要；离线缺失/不匹配报错，在线缺失/不匹配下载到唯一临时文件并校验后原子替换 |
| 下载结果 | `build/systemnnn-runtime/arm64-v8a/libsystemnnn.so` |
| TYN APK | `assets/engine-runtime/systemnnn.zip.xz`，内层 ZIP 仅一个根条目 `libsystemnnn.so` |

版本锁格式：

```properties
release=native-arm64-<7位小写提交摘要>-<十进制运行编号>
libsystemnnn.so=<64位小写十六进制SHA256>
```

下载以 TYN 代码审查过的锁文件为准；上游 `SHA256SUMS` 用于升级核对，构建时不从网络动态获取预期摘要。`runtime.md` 记录来源提交、后端、工具链、FFmpeg 摘要、测试结果、复建命令及固定到完整提交的许可/源码/重链接链接。来源与许可记录必须严格对应 SIRENA-Core 仓库、完整提交、Tag 短提交、大小和摘要；历史 PorisRora 记录仅供旧版本回退，不能为新库背书。

## 启动与存档

`SystemNnnHost.canOpen(File)` 以不区分 ASCII 大小写的 `spt/sys.spt` 作为目录识别标记。播放器启动后会校验脚本和资源。宿主先将游戏库目录解析成可访问的绝对文件系统路径，再用 `SystemNnnHost.createLaunchIntent(context, folder, title)` 构造同应用内的显式 Intent。Intent 沿用 `LAUNCH`、`FOLDER_PATH`、`GAME_TITLE` 和 `PROTOCOL_VERSION=1` 协议。标题文案仍由游戏自己的配置和贴图决定。

独立版和内置 TYN 都使用游戏目录下的 `sav`，兼容安装中已有的 `SAV` 等大小写。宿主可通过 `SystemNnnHost.saveDirectory(context, folder)` 获取该路径，播放器启动时会按需创建目录。剧情档使用 `dataN.sav` 或 `tdataN.sav`，全局进度使用对应的 `sysfile*.sav` 或 `tsysfile*.sav`。启用原版结果表的游戏同时使用 `result.sav`。宿主可通过 `SystemNnnHost.isPcGlobalSave` 筛选 PC 全局档。备份旧版未包含 PC 全局档时，恢复应保留现有 PC 全局档。切换播放器前请先退出当前游戏。

游戏的存档格式保存在 `emberfall-system.cfg`。启动先查 `init2`，再查 `init`。首次初始化全局档版号时，依次使用启用的 EXE 解析、通过区块校验的原版 `.org` 模板、游戏文件回退。V4 配置记录最终版号、正式或试玩标记、判定来源、EXT 起始编号与按写入顺序排列的数据块长度。配置写入失败时，本次游戏仍复用首次确定的存档格式。已有 `init2` 优先存放，其次是 `init`，两处都没有时创建 `init`。宿主可在单游戏引擎设置调用 `SystemNnnHost.saveLayoutConfig` 查看配置或手动重新分析。重生成的结果在下次打开游戏时使用。

首次用新版打开原游戏路径时，播放器会从当前应用的旧私有目录复制可迁移的全局进度。旧档保留，`sav` 中已有的 PC 全局档优先。要把旧独立版的进度带到 TYN，先用新版独立 APK 在原路径打开一次，迁移完成后退出，再用 TYN 启动同一游戏目录。应用设置各自保存。

宿主可在替换 Emberfall 存档前调用 `SystemNnnHost.canReplaceSaveSnapshot` 校验解包后的受管文件。校验只读取内容，覆盖输入日志顺序、存档文本和原生快照结构。游戏脚本和资源的一致性在实际读档时核对。仅含有效全局进度的备份可恢复到没有剧情档和流程图检查点的目录。迁移旧私有全局进度优先选择有效主档及与它匹配的扩展。

## 构建与更新

正式流程不再对播放器 APK 签名，也不再从 APK 提取运行库。本地从 Emberfall 源码复建单库：

```sh
python3 platform/android/build_runtime.py --native cxx --dist dist
python3 platform/android/verify_runtime.py --library dist/libsystemnnn.so
python3 platform/android/verify_runtime.py --dist dist --write-release --backend cxx
python3 platform/android/verify_runtime.py --dist dist --verify-dist
```

- 首发候选后端为 C++ baseline（`--native cxx`），静态 FFmpeg 8.1.3、`arm64-v8a`、API 26；Rust/wgpu 候选使用 Rust 1.96.0、`cargo-ndk` 4.1.2 单独验收，不混入首发 Release。
- 交付物为已 Strip 的 `dist/libsystemnnn.so`；未 Strip 库留在 `build/native-runtime/<backend>-arm64-static/` 供排障，不进入发行附件。
- 更新单库时：

1. 维护者在 Emberfall 手动运行 `native-runtime.yml`，先以 `publish=false` 试跑，确认构建/复核通过后再以 `publish=true` 正式发布，核对 Release 的完整目标提交与三项附件。
2. 在 TYN 更新 `gradle/systemnnn.properties` 的 `release` 与 `libsystemnnn.so` 两行版本锁，并同步 `engine/src/main/assets/licenses/systemnnn/` 来源、许可记录与 `tools/check-systemnnn-runtime.py` 校验。
3. 运行 `./gradlew fetchSystemNnnRuntime --no-daemon` 及 `./gradlew :app:verifyEngineIntegration testDebugUnitTest --no-daemon`，再执行来源、APK 与设备验收。JNI 契约未变化时无需改 Java 或 Gradle 任务。

`platform/android/package_tyn.py` 从已签名 APK 导出旧接入材料的方式仅保留为历史本地调试，不再属于正式流程。Rust 依赖许可清单由 `platform/android/gen_rust_licenses.py` 依据 `Cargo.lock`/`cargo metadata` 与本地 cargo registry 源生成；默认 C++ 单库不链接 Rust crate，声明见 `THIRD_PARTY_NOTICES.md`。

## 用修改过的 FFmpeg 重新链接单库

在 Emberfall 源码仓库根目录用 Linux、macOS 或 WSL 运行以下命令，将 `SYSTEMNNN_NDK` 指向 NDK r28，`ffmpeg_archive` 指向完整的 FFmpeg 源码压缩包并保留顶层目录结构。 [原版 FFmpeg n8.1.3 源码](https://codeload.github.com/FFmpeg/FFmpeg/tar.gz/refs/tags/n8.1.3)

```bash
ffmpeg_archive="$PWD/build/tyranor/ffmpeg-8.1.3-source.tar.gz"
relink_dir=$(mktemp -d)
bash platform/android/build_movie_codec.sh "$ffmpeg_archive" "$SYSTEMNNN_NDK" "$relink_dir/ffmpeg" static
cmake -S platform/android/player -B "$relink_dir/player" \
  -DCMAKE_TOOLCHAIN_FILE="$SYSTEMNNN_NDK/build/cmake/android.toolchain.cmake" \
  -DANDROID_ABI=arm64-v8a -DANDROID_PLATFORM=android-26 -DANDROID_STL=c++_static \
  -DCMAKE_BUILD_TYPE=Release -DMOVIE_CODEC_ROOT="$relink_dir/ffmpeg" -DMOVIE_CODEC_LINKAGE=static
cmake --build "$relink_dir/player" --parallel 6 --target systemnnn
```

产物 `$relink_dir/player/libsystemnnn.so` 需用 NDK `llvm-objcopy --strip-unneeded` 处理后用于本地验证；正式接入或发版须重新经过 `native-runtime.yml` 构建、复核并更新锁文件、来源与许可记录。FFmpeg 许可证为 [LGPL 2.1 或更高版本](https://github.com/FFmpeg/FFmpeg/blob/n8.1.3/COPYING.LGPLv2.1)，第三方声明见[THIRD_PARTY_NOTICES.md](https://github.com/SIRENA-Core/SystemNNN-Emberfall/blob/main/THIRD_PARTY_NOTICES.md)。
