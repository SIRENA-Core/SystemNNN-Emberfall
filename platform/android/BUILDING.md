# 构建与 TYN 接入

以下命令均在仓库根目录执行。

## Android APK

### 前置依赖

- Python 3.9 或以上。
- JDK 17（`java`、`javac`、`keytool` 可用，或设置 `JAVA_HOME`）。
- Android SDK Platform 36 与 Build-Tools 36.0.0；脚本优先使用 36.0.0，缺失时回退到已安装的最高 build-tools 版本，`android.jar` 优先 android-36，缺失时回退到最高平台。
- Android NDK r28（Git 工作区为 28.0.13004108）。
- `curl`（下载 FFmpeg 源码）。
- C++ 基线构建另需 CMake 3.22 或以上；Rust 链路另需 Rust 1.96.0（由 `rust-toolchain.toml` 固定）、`cargo-ndk` 4.1.2 与 `aarch64-linux-android` target（`rustup target add aarch64-linux-android`）。

Rust 链路不需要 WSL；macOS/Linux 原生构建与 Windows/WSL 构建共用同一套脚本。新链路（Rust cdylib）验收前，Windows/WSL 发布链路保持可用。

### 环境变量

- `ANDROID_SDK_ROOT` 或 `ANDROID_HOME`：Android SDK 路径。未设置时 macOS 探测 `~/Library/Android/sdk`，Linux 探测 `~/Android/Sdk`、`~/Android/sdk` 与 `/usr/lib/android-sdk`。
- `JAVA_HOME`：JDK 17 路径。未设置时使用 PATH 中的 `java`/`javac`/`keytool`（Windows 另可回退 `%LOCALAPPDATA%/CodexTools/SystemNNN-M` 的旧布局）。
- `SYSTEMNNN_NDK`：NDK r28 路径；未设置时使用 SDK 下最新的 28.x（其次 27.x）NDK。
- `EMBERFALL_SIGN_STORE`：签名密钥库路径；`EMBERFALL_SIGN_PASSWORD`：密钥口令（首次构建自动生成调试 PKCS12，文件与目录权限 0600/0700）；`EMBERFALL_SIGN_ALIAS`：密钥别名（默认 `emberfall`，兼容旧别名 `emberfall-debug`）。未指定密钥库时，macOS/Linux 使用 `~/.config/emberfall/debug-signing/emberfall-debug.p12`，Windows 使用 `%LOCALAPPDATA%/CodexTools/SystemNNN-M/debug-signing/emberfall-debug.p12`。
- `EMBERFALL_MOVIE_CODEC_ROOT`：Rust 构建时由脚本自动指向本次 FFmpeg 构建目录；手工执行 `cargo ndk` 时需自行设置。

### macOS / Linux 原生构建

```sh
export ANDROID_SDK_ROOT="$HOME/Library/Android/sdk"   # Linux 按实际路径
export JAVA_HOME="$(/usr/libexec/java_home -v 17)"    # Linux 直接用 JDK 17 路径
export EMBERFALL_SIGN_PASSWORD='<本地口令>'

# C++ 基线（默认 shared FFmpeg，输出 build/tyranor/SystemNNN-Emberfall-0.8.1-arm64.apk）
python3 platform/android/build_player.py

# Rust 胶水层 + wgpu 呈现（cargo-ndk 产 libsystemnnn.so，输出 ...-rust-arm64.apk）
python3 platform/android/build_player.py --native rust

# 单库布局，FFmpeg 静态链接进 libsystemnnn.so
python3 platform/android/build_player.py --movie-codec-linkage static
python3 platform/android/build_player.py --native rust --movie-codec-linkage static

# 自定义 APK 输出路径
python3 platform/android/build_player.py --native rust --output build/tyranor/SystemNNN-Emberfall-0.8.1-rust-p5-arm64.apk
```

`--native rust` 默认使用 FFmpeg 共享库。加上 `--movie-codec-linkage static` 生成 `...-rust-single-arm64.apk`，与分离版使用不同的原生构建目录。脚本对 Rust cdylib 执行 `llvm-objcopy --strip-unneeded`，APK 校验包含 `apksigner verify` 与 `zipalign -c -P 16 4`。

### Windows / WSL 构建

在 Windows 的仓库根目录构建 Android APK。需要 Python 3.9 或以上、JDK 17、Android SDK Platform 36、Build Tools 36.0.0 和 `curl.exe`。WSL 中需要 CMake、GNU Make、`flock`（util-linux）和 Linux 版 Android NDK r28。按安装位置填写以下路径。

```powershell
$env:JAVA_HOME = 'C:\Java\jdk-17'
$env:ANDROID_SDK_ROOT = 'C:\Android\Sdk'
$env:SYSTEMNNN_NDK = '/opt/android-ndk-r28'
$env:EMBERFALL_SIGN_PASSWORD = '<本地口令>'
python platform/android/build_player.py
```

脚本默认使用 Ubuntu WSL 发行版，可通过 `SYSTEMNNN_WSL_DISTRO` 指定其他发行版。首次构建会下载 FFmpeg 源码并交叉编译。默认输出为 `build/tyranor/SystemNNN-Emberfall-0.8.1-arm64.apk`。加上 `--movie-codec-linkage static` 可在本地生成供提取单个 `.so` 使用的 `build/tyranor/SystemNNN-Emberfall-0.8.1-single-arm64.apk`。构建脚本使用本地调试密钥，覆盖安装要求新旧 APK 证书一致。`--native rust` 需要非 Windows 宿主的 cargo-ndk 工具链。

### FFmpeg 本地编译与校验

`build_player.py` 首次构建会下载 `ffmpeg-8.1.3-source.tar.gz` 并校验固定 sha256（`09f990289327d3ebfedf4fc15cae3f884a65dab7a5aac7bbb5b01ff83900efd9`），不匹配即拒绝使用。缓存的源码树解压完整后才发布，中断的旧树移入同级的 `source-previous.*`。手工重建五个共享库：

```sh
bash platform/android/build_movie_codec.sh \
  build/tyranor/ffmpeg-8.1.3-source.tar.gz \
  "$SYSTEMNNN_NDK" \
  build/tyranor/movie-codec-arm64/8.1.3 \
  shared
```

脚本在 macOS/Linux 上自动选择 NDK 的 `prebuilt/darwin-x86_64` 或 `linux-x86_64` LLVM 工具链，并用 mkdir/Python fcntl 锁替代 `flock` 硬依赖。

### 回归测试与 TYN 导出

```sh
cargo test --locked

# 主机 C++ 测试（Linux、WSL 或 macOS）
cmake -S platform/scene -B build/scene-host-debug -DCMAKE_BUILD_TYPE=Debug
cmake --build build/scene-host-debug --parallel 4
(cd build/scene-host-debug && ctest --output-on-failure)

python3 platform/android/package_tyn.py --layout split --apk build/tyranor/SystemNNN-Emberfall-0.8.1-rust-p5-arm64.apk
```

`package_tyn.py` 现在复用 `build_player.py` 的 SDK/JDK/build-tools 探测，`--apk` 可指定任意已签名 ARM64 APK；`--layout split` 校验 `lib/` 恰为 `libsystemnnn.so` + 五个 FFmpeg 共享库，`--layout single` 校验单库。导出包内 `source/` 包含 Rust 工作区（`Cargo.toml`、`Cargo.lock`、`crates/`、`.cargo/`、`rust-toolchain.toml`、`deny.toml`）与 `docs/`。旧 APK 若不含 `assets/licenses/rust-licenses.txt`，导出时会从当前 `Cargo.lock` 重新生成。

单独构建核心库与探针的命令和公开头文件见 [核心说明](../../core/README.md)。

## 从源码接入 TYN

维护者可按[接入说明](tyn/README.md)将宿主与运行库合入 TYN 的 `:engine`，再合并游戏识别、启动和存档入口。接入包保留原 Java 包名与 JNI 约定。更新后的独立 APK 打开原游戏目录时，会将本应用的旧私有存档复制到游戏的 `sav`，供有该目录读写权限的内置版使用；TYN 本身不能直接读取另一个应用的私有目录。

```powershell
python platform/android/package_tyn.py --layout split
python platform/android/package_tyn.py --layout single
```

先构建对应布局的 APK，再执行本地导出（macOS/Linux 将 `python` 换成 `python3`）。输出包含宿主源码、配置合并片段、引擎构建源码、Rust 工作区源码及 FFmpeg 源码。
