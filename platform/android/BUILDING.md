# 构建与 TYN 接入

以下命令均在仓库根目录执行。TYN 内置 SystemNNN 的正式输入是 GitHub Release 的 ARM64 单库 `libsystemnnn.so`，不再从签名 APK 提取运行库；本地播放器 APK 仅用于独立运行与调试。

## 一、单库发行（正式 TYN 输入）

### 前置依赖

- Python 3.9 或以上。
- Android NDK r28 修订 **28.0.13004108**（环境变量 `SYSTEMNNN_NDK` 可指定路径，默认探测 SDK 下的 NDK）。
- CMake 3.22 或以上（C++ baseline）；`curl`、`make`（Linux/macOS 原生构建）。
- Rust 候选（`--native rust`，非首发默认）：Rust 1.96.0（`rust-toolchain.toml` 固定）、`cargo-ndk` 4.1.2、`aarch64-linux-android` target（`rustup target add aarch64-linux-android`）。
- 独立单库构建**不需要签名密钥、Java、APK 工具或播放器 Manifest**。

### 环境变量

- `ANDROID_SDK_ROOT` 或 `ANDROID_HOME`：Android SDK 路径；未设置时 macOS 探测 `~/Library/Android/sdk`，Linux 探测 `~/Android/Sdk`、`~/Android/sdk`、`/usr/lib/android-sdk`。
- `SYSTEMNNN_NDK`：NDK r28 路径；未设置时优先使用 SDK 下修订 `28.0.13004108`。
- `GITHUB_SHA` 或 `--commit`：写入 `runtime.md` 的完整 40 位来源提交；本地默认取 `git rev-parse HEAD`。

### 构建与验证

```sh
# 独立单库（固定静态 FFmpeg 8.1.3，输出 dist/libsystemnnn.so）
python3 platform/android/build_runtime.py --native cxx --dist dist

# ELF/JNI/依赖校验；生成 SHA256SUMS 与 runtime.md（在最终产物上写入）
python3 platform/android/verify_runtime.py --library dist/libsystemnnn.so
python3 platform/android/verify_runtime.py --dist dist --write-release --backend cxx \
  --test-result "verify_runtime.py self-test (14 cases): PASS"
python3 platform/android/verify_runtime.py --dist dist --verify-dist

# 验证器正/负向自测（需要 dist/libsystemnnn.so 与 NDK）
python3 platform/android/verify/test_verify_runtime.py -v
```

- `build_runtime.py` 的 `--native` 必填（`cxx` 或 `rust`），单库固定静态链接 FFmpeg；`dist/` 只写已 Strip 的 `libsystemnnn.so`，未 Strip 库留在 `build/native-runtime/<backend>-arm64-static/libsystemnnn.so` 供排障。
- 构建信息写在 `build/native-runtime/<backend>-arm64-static/build-info.json`，不进入 `dist/`。
- FFmpeg 源码首次下载后校验固定 SHA-256 `09f990289327d3ebfedf4fc15cae3f884a65dab7a5aac7bbb5b01ff83900efd9`；缓存目录 `build/tyranor/movie-codec-arm64/<sha256>/` 的 key 覆盖源码摘要、`build_movie_codec.sh` 内容摘要、NDK 路径与修订、ABI、API、链接模式与后端。
- 宿主与 JVM 回归：

```sh
cmake -S platform/scene -B build/scene-host -DCMAKE_BUILD_TYPE=Release
cmake --build build/scene-host --parallel 4
ctest --test-dir build/scene-host --output-on-failure
cargo test --locked
```

### GitHub Actions 发布

- 工作流：[.github/workflows/native-runtime.yml](../.github/workflows/native-runtime.yml)，仅手动 `workflow_dispatch`，输入布尔 `publish`（默认 `false`），仅 `main` 分支可发布。
- 构建任务只读、固定 NDK 修订，执行宿主测试（`platform/scene` ctest，含 `emberfall-android-jvm`）、独立单库构建、验证器自测与 `--write-release`，只上传 `libsystemnnn.so`、`SHA256SUMS`、`runtime.md` 三项临时 Artifact。
- 独立复核任务重新下载 Artifact，在无构建树目录运行 `verify_runtime.py --dist downloaded --verify-dist`，不重新编译替换待发布文件。
- 发布任务依赖全部检查成功、限定 `inputs.publish == true` 且 `refs/heads/main`、使用 `release` 环境并仅在该任务获得 `contents: write`；Tag 为 `native-arm64-${GITHUB_SHA:0:7}-${GITHUB_RUN_NUMBER}`，创建 Release 前检查 Tag 与 Release 是否已存在，存在即拒绝覆盖；使用完整 `GITHUB_SHA` 作为目标提交并以 `runtime.md` 作为说明。
- Release 附件白名单固定为 `libsystemnnn.so`、`SHA256SUMS`、`runtime.md`，下载地址：`https://github.com/SIRENA-Core/SystemNNN-Emberfall/releases/download/{release}/libsystemnnn.so`。
- 首次先以 `publish=false` 试跑（不产生 Tag/Release），确认结果后再正式发布并匿名重新下载核对摘要。
- `runtime.md` 记录完整提交、版本、后端、工具链、FFmpeg 摘要与缓存 key、库大小/摘要、测试结果、复建命令，以及固定到完整提交的源码、LICENSE、THIRD_PARTY_NOTICES、FFmpeg 源码与 LGPL 许可、构建脚本、静态重链接说明和第三方许可链接；发布前检查这些文件存在且 runtime.md 不泄漏本机路径。

## 二、本地播放器 APK（独立运行 / 调试）

本地播放器 APK 仍支持 macOS/Linux 与 Windows/WSL，用于独立播放器验证与历史发行，不是 TYN 内置运行库的正式来源。

### 前置依赖

- Python 3.9+、JDK 17（`java`、`javac`、`keytool` 可用或设置 `JAVA_HOME`）。
- Android SDK Platform 36 与 Build-Tools 36.0.0（缺失时回退最高版本）、`android.jar` 优先 android-36。
- Android NDK r28（`SYSTEMNNN_NDK` 可覆盖）、CMake 3.22+、`curl`；Rust APK 另需 Rust 1.96.0、`cargo-ndk` 4.1.2 与 `aarch64-linux-android`。

### 签名变量

- `EMBERFALL_SIGN_STORE` / `EMBERFALL_SIGN_PASSWORD` / `EMBERFALL_SIGN_ALIAS`：仅本地播放器 APK 使用。未指定密钥库时使用 `~/.config/emberfall/debug-signing/emberfall-debug.p12`（Windows 使用 `%LOCALAPPDATA%/CodexTools/SystemNNN-M/debug-signing/`）；首次构建自动生成调试 PKCS12，权限 0600/0700。独立单库脚本不读取这些变量。

### macOS / Linux

```sh
export EMBERFALL_SIGN_PASSWORD='<本地口令>'

python3 platform/android/build_player.py                      # C++ 基线（默认 shared FFmpeg）
python3 platform/android/build_player.py --native rust        # Rust 胶水层 + wgpu
python3 platform/android/build_player.py --movie-codec-linkage static
python3 platform/android/build_player.py --native rust --movie-codec-linkage static
python3 platform/android/build_player.py --native rust --output build/tyranor/Emberfall-local-arm64.apk
```

### Windows / WSL

需要 Python 3.9+、JDK 17、Android SDK Platform 36、Build-Tools 36.0.0、`curl.exe`；WSL 中需要 CMake、GNU Make、`flock` 与 Linux 版 Android NDK r28。

```powershell
$env = @{ JAVA_HOME='C:\Java\jdk-17'; ANDROID_SDK_ROOT='C:\Android\Sdk'; SYSTEMNNN_NDK='/opt/android-ndk-r28'; EMBERFALL_SIGN_PASSWORD='<本地口令>' }
python platform/android/build_player.py
```

### FFmpeg 本地编译与校验

`build_runtime.py`（`build_player.py` 共用）下载 `ffmpeg-8.1.3-source.tar.gz` 并校验固定 SHA-256，按缓存 key 构建 static 或 shared 前缀；`build_movie_codec.sh` 保持选项与锁定文件不变。手工重建示例：

```sh
bash platform/android/build_movie_codec.sh \
  build/tyranor/ffmpeg-8.1.3-source.tar.gz \
  "${SYSTEMNNN_NDK:-$HOME/Library/Android/sdk/ndk/28.0.13004108}" \
  build/tyranor/movie-codec-manual/8.1.3-static \
  static
```

脚本在 macOS/Linux 自动选择 NDK 的 Darwin/Linux LLVM 工具链，并用 mkdir/Python fcntl 锁替代 `flock` 硬依赖。

## 三、TYN 内置接入

TYN 保留 `SystemNnnAdapter`、`SystemNnnHost`、`PlayerActivity`、`:systemnnn` 进程、存档与启动协议，只消费本仓库 Release 的 ARM64 单库；具体契约、版本锁与更新/回退步骤见[TYN 内置接入说明](tyn/README.md)。历史 `platform/android/package_tyn.py` 从已签名 APK 导出材料的方式仅保留为本地调试/历史回退，不再属于正式接入流程。
