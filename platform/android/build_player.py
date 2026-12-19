"""Build the TYN runtime APK from this checkout.

Windows hosts keep using WSL (Ubuntu) for FFmpeg/CMake and native Windows tools for
packaging; macOS and Linux hosts build with the local Android SDK/NDK toolchains.
"""
import argparse
import hashlib
import os
import re
import shutil
import subprocess
import sys
import tempfile
import zipfile
from pathlib import Path
from xml.etree import ElementTree

ANDROID = Path(__file__).resolve().parent
ROOT = ANDROID.parents[1]
PLAYER = ANDROID / "player"
OUTPUT = ROOT / "build/tyranor"
PACKAGE = "com.tyranor.runtime.systemnnn"
MOVIE_CODEC_VERSION = "8.1.3"
MOVIE_CODEC_LIBS = ("avformat", "avcodec", "swscale", "swresample", "avutil")
FFMPEG_SOURCE = f"ffmpeg-{MOVIE_CODEC_VERSION}-source.tar.gz"
FFMPEG_SOURCE_URL = f"https://codeload.github.com/FFmpeg/FFmpeg/tar.gz/refs/tags/n{MOVIE_CODEC_VERSION}"
FFMPEG_SOURCE_SHA256 = "09f990289327d3ebfedf4fc15cae3f884a65dab7a5aac7bbb5b01ff83900efd9"
SIGN_STORE_ENV = "EMBERFALL_SIGN_STORE"
SIGN_PASSWORD_ENV = "EMBERFALL_SIGN_PASSWORD"
SIGN_ALIAS_ENV = "EMBERFALL_SIGN_ALIAS"
DEFAULT_SIGN_ALIAS = "emberfall"
LEGACY_SIGN_ALIAS = "emberfall-debug"
WINDOWS = os.name == "nt"

def apk_filename(version, linkage, native_mode="cxx"):
    suffix = "-single" if linkage == "static" else ""
    rust = "-rust" if native_mode == "rust" else ""
    return f"SystemNNN-Emberfall-{version}{rust}{suffix}-arm64.apk"

def run(args, cwd=None, env=None):
    subprocess.run([str(arg) for arg in args], cwd=cwd, env=env, check=True)

def linux(path):
    return Path("/mnt") / path.drive[0].lower() / path.as_posix()[3:]

def windows_local_root():
    return Path(os.environ["LOCALAPPDATA"]) / "CodexTools/SystemNNN-M"

def sha256_file(path):
    digest = hashlib.sha256()
    with open(path, "rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()

def ensure_ffmpeg_archive():
    OUTPUT.mkdir(parents=True, exist_ok=True)
    archive = OUTPUT / FFMPEG_SOURCE
    if archive.is_file():
        digest = sha256_file(archive)
        if digest != FFMPEG_SOURCE_SHA256:
            raise SystemExit(
                f"error: sha256 mismatch for cached {archive}: expected {FFMPEG_SOURCE_SHA256}, got {digest}. "
                "Delete the file to download it again."
            )
        return archive
    partial = archive.with_suffix(".partial")
    curl = "curl.exe" if WINDOWS else "curl"
    try:
        run([curl, "-fL", "--proto", "=https", "--proto-redir", "=https", "--retry", "2",
             "--connect-timeout", "15", "--max-time", "300", "-o", partial, FFMPEG_SOURCE_URL])
    except subprocess.CalledProcessError:
        if partial.exists():
            partial.unlink()
        raise
    digest = sha256_file(partial)
    if digest != FFMPEG_SOURCE_SHA256:
        partial.unlink()
        raise SystemExit(
            f"error: downloaded FFmpeg source sha256 mismatch: expected {FFMPEG_SOURCE_SHA256}, got {digest}; "
            "refusing to use the archive."
        )
    partial.replace(archive)
    return archive

def prepare_movie_codec(linkage, ndk, wsl=None):
    archive = ensure_ffmpeg_archive()
    suffix = "-static" if linkage == "static" else ""
    codec = OUTPUT / "movie-codec-arm64" / (MOVIE_CODEC_VERSION + suffix)
    if WINDOWS:
        run(wsl + ["bash", linux(ANDROID / "build_movie_codec.sh").as_posix(),
                   linux(archive).as_posix(), ndk, linux(codec).as_posix(), linkage])
    else:
        run(["bash", ANDROID / "build_movie_codec.sh", archive, ndk, codec, linkage])
    return codec

def build_rust_native(native, sdk, ndk, codec, linkage):
    """Build the Rust cdylib using the same FFmpeg layout as the APK."""
    if WINDOWS:
        raise SystemExit("error: --native rust requires a non-Windows host (cargo-ndk)")
    cargo = os.getenv("CARGO") or shutil.which("cargo")
    if not cargo:
        raise SystemExit("error: cargo not found on PATH; install Rust 1.96 and cargo-ndk")
    env = os.environ.copy()
    env["ANDROID_HOME"] = str(sdk)
    env["ANDROID_SDK_ROOT"] = str(sdk)
    env["ANDROID_NDK_HOME"] = str(ndk)
    env["ANDROID_NDK_ROOT"] = str(ndk)
    env["NDK_HOME"] = str(ndk)
    env["EMBERFALL_MOVIE_CODEC_ROOT"] = str(codec)
    env["EMBERFALL_MOVIE_CODEC_LINKAGE"] = linkage
    probe = subprocess.run([str(cargo), "ndk", "--version"], capture_output=True, text=True)
    if probe.returncode != 0:
        raise SystemExit(
            "error: cargo-ndk is required for --native rust; install it with `cargo install cargo-ndk`"
            + (f" ({probe.stderr.strip()})" if probe.stderr.strip() else "")
        )
    run([cargo, "ndk", "-t", "arm64-v8a", "-P", "26", "build", "--locked", "--release",
         "-p", "emberfall-android"], cwd=ROOT, env=env)
    target = env.get("CARGO_TARGET_DIR") or env.get("CARGO_BUILD_TARGET_DIR") or "target"
    built = ROOT / target / "aarch64-linux-android/release/libsystemnnn.so"
    if not built.is_file():
        raise SystemExit(f"error: Rust cdylib not found at {built}")
    native.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(built, native / "libsystemnnn.so")

def verify_rust_single_library(library, ndk):
    """Reject an accidentally reused split build before packaging a single .so."""
    tool = ndk_llvm_bin(ndk) / "llvm-readelf"
    if not tool.is_file():
        raise SystemExit(f"error: NDK llvm-readelf not found: {tool}")
    dynamic = subprocess.check_output([tool, "--dynamic", library], text=True)
    needed = re.findall(r"\(NEEDED\)[^\n]*\[([^\]]+)\]", dynamic)
    if not needed:
        raise SystemExit(f"error: no ELF runtime dependencies found for {library}")
    split = {f"lib{name}" for name in MOVIE_CODEC_LIBS} | {"libc++_shared"}
    unexpected = [name for name in needed if name.partition(".so")[0] in split]
    if unexpected:
        raise SystemExit(f"error: single-library Rust build requires extra libraries: {unexpected}")

def version_numbers(name):
    return tuple(int(part) for part in re.findall(r"\d+", name))

def resolve_sdk():
    if WINDOWS:
        value = os.getenv("ANDROID_SDK_ROOT") or os.getenv("ANDROID_HOME")
        return Path(value) if value else windows_local_root() / "android-sdk"
    for name in ("ANDROID_SDK_ROOT", "ANDROID_HOME"):
        value = os.getenv(name)
        if value:
            sdk = Path(value).expanduser()
            if not sdk.is_dir():
                raise SystemExit(f"error: {name}={value} does not exist")
            return sdk
    if sys.platform == "darwin":
        candidates = [Path.home() / "Library/Android/sdk"]
    else:
        candidates = [Path.home() / "Android/Sdk", Path.home() / "Android/sdk"]
        if sys.platform.startswith("linux"):
            candidates.append(Path("/usr/lib/android-sdk"))
    for candidate in candidates:
        if candidate.is_dir():
            return candidate
    raise SystemExit(
        "error: Android SDK not found; set ANDROID_SDK_ROOT (or ANDROID_HOME) or install the SDK in "
        + ", ".join(str(path) for path in candidates)
    )

def resolve_build_tools(sdk):
    root = sdk / "build-tools"
    if not root.is_dir():
        raise SystemExit(f"error: Android build-tools not found under {root}; install build-tools 36.0.0")
    preferred = root / "36.0.0"
    if preferred.is_dir():
        return preferred
    candidates = []
    for entry in root.iterdir():
        if entry.is_dir():
            numbers = version_numbers(entry.name)
            if numbers:
                candidates.append((numbers, entry))
    if not candidates:
        raise SystemExit(f"error: no Android build-tools versions found under {root}")
    return max(candidates, key=lambda item: item[0])[1]

def resolve_android_jar(sdk):
    platforms = sdk / "platforms"
    exact = platforms / "android-36" / "android.jar"
    if exact.is_file():
        return exact
    candidates = []
    if platforms.is_dir():
        for entry in platforms.iterdir():
            jar = entry / "android.jar"
            if entry.is_dir() and jar.is_file():
                numbers = version_numbers(entry.name)
                if numbers:
                    candidates.append((numbers, jar))
    if candidates:
        return max(candidates, key=lambda item: item[0])[1]
    raise SystemExit(
        f"error: android.jar not found (looked for {exact} and any platform under {platforms}); "
        "install a matching Android platform"
    )

def resolve_ndk(sdk):
    override = os.getenv("SYSTEMNNN_NDK")
    if override:
        ndk = Path(override).expanduser()
        if not ndk.is_dir():
            raise SystemExit(f"error: SYSTEMNNN_NDK points to a missing directory: {ndk}")
        if not (ndk / "build/cmake/android.toolchain.cmake").is_file():
            raise SystemExit(f"error: {ndk} is not an Android NDK (missing build/cmake/android.toolchain.cmake)")
        return ndk
    root = sdk / "ndk"
    if not root.is_dir():
        raise SystemExit(f"error: Android NDK not found under {root}; install NDK 28.x or set SYSTEMNNN_NDK")
    candidates = []
    for entry in root.iterdir():
        if not entry.is_dir():
            continue
        if not (entry / "build/cmake/android.toolchain.cmake").is_file():
            continue
        numbers = version_numbers(entry.name)
        if numbers:
            candidates.append((numbers, entry))
    if not candidates:
        raise SystemExit(f"error: no usable Android NDK found under {root}; set SYSTEMNNN_NDK")
    candidates.sort(key=lambda item: item[0], reverse=True)
    for major in (28, 27):
        for numbers, entry in candidates:
            if numbers[0] == major:
                return entry
    return candidates[0][1]

def ndk_llvm_bin(ndk):
    prebuilt = ndk / "toolchains/llvm/prebuilt"
    if sys.platform == "darwin":
        names = ("darwin-x86_64", "linux-x86_64")
    elif sys.platform.startswith("linux"):
        names = ("linux-x86_64", "darwin-x86_64")
    else:
        names = ("linux-x86_64", "darwin-x86_64")
    for name in names:
        candidate = prebuilt / name / "bin"
        if candidate.is_dir():
            return candidate
    raise SystemExit(
        f"error: no supported NDK LLVM toolchain (linux-x86_64/darwin-x86_64) under {prebuilt}; "
        "install a complete Android NDK or set SYSTEMNNN_NDK"
    )

def wsl_ndk_tool(wsl, ndk, tool):
    probe = ("for host in linux-x86_64 darwin-x86_64; do "
             'if [ -x "$1/toolchains/llvm/prebuilt/$host/bin/$2" ]; then printf "%s\\n" "$host"; exit 0; fi; '
             "done; exit 1")
    result = subprocess.run(wsl + ["sh", "-c", probe, "sh", ndk, tool], capture_output=True, text=True)
    if result.returncode != 0 or not result.stdout.strip():
        raise SystemExit(f"error: NDK tool {tool} not found under {ndk}/toolchains/llvm/prebuilt")
    host = result.stdout.strip()
    return f"{ndk}/toolchains/llvm/prebuilt/{host}/bin/{tool}"

def resolve_jdk_tools():
    suffix = ".exe" if WINDOWS else ""
    home = None
    java_home = os.getenv("JAVA_HOME")
    if java_home:
        home = Path(java_home)
    elif WINDOWS:
        legacy = Path.home() / ".gradle/jdks/eclipse_adoptium-17-amd64-windows.2"
        if (legacy / "bin" / f"java{suffix}").is_file():
            home = legacy
    tools = {}
    for name in ("java", "javac", "keytool"):
        if home is not None:
            candidate = home / "bin" / f"{name}{suffix}"
            if not candidate.is_file():
                raise SystemExit(f"error: {candidate} not found; check JAVA_HOME")
        else:
            found = shutil.which(name)
            if not found:
                raise SystemExit(f"error: {name} not found on PATH and JAVA_HOME is not set; install JDK 17")
            candidate = Path(found)
        tools[name] = candidate
    return tools

def resolve_cmake():
    found = shutil.which("cmake")
    if not found:
        raise SystemExit("error: cmake not found on PATH; install CMake 3.22 or newer")
    return Path(found)

def keytool_has_alias(keytool, store, alias):
    result = subprocess.run(
        [str(keytool), "-list", "-keystore", str(store), "-alias", alias,
         "-storepass:env", SIGN_PASSWORD_ENV],
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
    )
    return result.returncode == 0

def resolve_signing(jdk):
    password = os.environ.get(SIGN_PASSWORD_ENV)
    if not password:
        raise SystemExit(
            f"error: {SIGN_PASSWORD_ENV} is not set. Export the signing key password before building; "
            f"when the keystore does not exist a debug PKCS12 key is generated with {SIGN_STORE_ENV} "
            "or the default debug path."
        )
    store_value = os.environ.get(SIGN_STORE_ENV)
    if store_value:
        store = Path(store_value).expanduser()
        if not store.is_absolute():
            store = Path.cwd() / store
    elif WINDOWS:
        store = windows_local_root() / "debug-signing/emberfall-debug.p12"
    else:
        store = Path.home() / ".config/emberfall/debug-signing/emberfall-debug.p12"
    alias = os.environ.get(SIGN_ALIAS_ENV) or DEFAULT_SIGN_ALIAS
    if not os.environ.get(SIGN_ALIAS_ENV) and store.is_file():
        keytool = jdk["keytool"]
        if not keytool_has_alias(keytool, store, alias) and keytool_has_alias(keytool, store, LEGACY_SIGN_ALIAS):
            alias = LEGACY_SIGN_ALIAS
    return store, alias

def ensure_signing_key(keytool, store, alias):
    if store.is_file():
        if not WINDOWS:
            os.chmod(store, 0o600)
        return
    parent = store.parent
    if WINDOWS:
        parent.mkdir(parents=True, exist_ok=True)
    else:
        created = not parent.exists()
        parent.mkdir(parents=True, exist_ok=True, mode=0o700)
        if parent != Path.home() and (created or parent.name == "debug-signing"):
            os.chmod(parent, 0o700)
    run([keytool, "-genkeypair", "-keystore", store, "-storetype", "PKCS12", "-alias", alias,
         "-storepass:env", SIGN_PASSWORD_ENV, "-keypass:env", SIGN_PASSWORD_ENV,
         "-dname", "CN=Emberfall Debug", "-keyalg", "RSA", "-keysize", "2048",
         "-validity", "10000", "-noprompt"])
    if not store.is_file():
        raise SystemExit(f"error: keytool did not create signing keystore {store}")
    if not WINDOWS:
        os.chmod(store, 0o600)

def main():
    manifest = PLAYER / "AndroidManifest.xml"
    version = ElementTree.parse(manifest).getroot().attrib["{http://schemas.android.com/apk/res/android}versionName"]
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--movie-codec-linkage", choices=("shared", "static"), default="shared",
                        help="link FFmpeg as separate shared libraries or embed it in libsystemnnn.so")
    parser.add_argument("--native", choices=("cxx", "rust"), default="cxx",
                        help="produce libsystemnnn.so with the baseline C++ JNI (cxx) or the Rust cdylib (rust)")
    parser.add_argument("--output", type=Path, help="override the versioned APK output path")
    args = parser.parse_args()
    linkage = args.movie_codec_linkage
    native_mode = args.native
    OUTPUT.mkdir(parents=True, exist_ok=True)

    local = None
    wsl = None
    sdk = resolve_sdk()
    bt = resolve_build_tools(sdk)
    jar = resolve_android_jar(sdk)
    jdk = resolve_jdk_tools()
    if WINDOWS:
        local = windows_local_root()
        wsl = ["wsl", "-d", os.getenv("SYSTEMNNN_WSL_DISTRO", "Ubuntu"), "--"]
        ndk = os.getenv("SYSTEMNNN_NDK")
        if not ndk:
            distro_home = subprocess.check_output(wsl + ["printenv", "HOME"], encoding="utf-8").strip()
            ndk = distro_home + "/.cache/systemnnn-m/toolchains/android-ndk-r28"
        cmake = None
        ndk_path = None
    else:
        ndk_path = resolve_ndk(sdk)
        ndk = str(ndk_path)
        cmake = resolve_cmake()

    key_store, key_alias = resolve_signing(jdk)

    aapt2 = bt / ("aapt2.exe" if WINDOWS else "aapt2")
    zipalign = bt / ("zipalign.exe" if WINDOWS else "zipalign")
    d8_jar = bt / "lib/d8.jar"
    apksigner_jar = bt / "lib/apksigner.jar"
    for path in (aapt2, zipalign, d8_jar, apksigner_jar):
        if not path.is_file():
            raise SystemExit(f"error: required Android build-tool file not found: {path}")

    codec = prepare_movie_codec(linkage, ndk, wsl)
    print(f"native mode: {native_mode}", flush=True)
    if native_mode == "rust":
        native = OUTPUT / ("rust-arm64-static" if linkage == "static" else "rust-arm64")
        build_rust_native(native, sdk, ndk_path, codec, linkage)
    else:
        native = OUTPUT / "native-arm64"
        if WINDOWS:
            run(wsl + ["cmake", "-S", linux(PLAYER).as_posix(), "-B", linux(native).as_posix(),
                       "-DCMAKE_TOOLCHAIN_FILE=" + ndk + "/build/cmake/android.toolchain.cmake",
                       "-DANDROID_ABI=arm64-v8a", "-DANDROID_PLATFORM=android-26",
                       "-DANDROID_STL=c++_static", "-DCMAKE_BUILD_TYPE=Release",
                       "-DMOVIE_CODEC_ROOT=" + linux(codec).as_posix(), "-DMOVIE_CODEC_LINKAGE=" + linkage])
            run(wsl + ["cmake", "--build", linux(native).as_posix(), "--parallel", "6", "--target", "systemnnn"])
        else:
            run([cmake, "-S", PLAYER, "-B", native,
                 "-DCMAKE_TOOLCHAIN_FILE=" + str(ndk_path / "build/cmake/android.toolchain.cmake"),
                 "-DANDROID_ABI=arm64-v8a", "-DANDROID_PLATFORM=android-26",
                 "-DANDROID_STL=c++_static", "-DCMAKE_BUILD_TYPE=Release",
                 "-DMOVIE_CODEC_ROOT=" + str(codec), "-DMOVIE_CODEC_LINKAGE=" + linkage])
            run([cmake, "--build", native, "--parallel", "6", "--target", "systemnnn"])

    if WINDOWS:
        local.mkdir(parents=True, exist_ok=True)
        temp = tempfile.TemporaryDirectory(prefix="player-", dir=local)
    else:
        temp = tempfile.TemporaryDirectory(prefix="emberfall-player-", dir=OUTPUT)
    with temp as tmp:
        stage = Path(tmp)
        packed_lib = native / "libsystemnnn-package.so"
        if WINDOWS:
            objcopy = wsl_ndk_tool(wsl, ndk, "llvm-objcopy")
            run(wsl + [objcopy, "--strip-unneeded",
                       linux(native / "libsystemnnn.so").as_posix(), linux(packed_lib).as_posix()])
        else:
            objcopy = ndk_llvm_bin(ndk_path) / "llvm-objcopy"
            if not objcopy.is_file():
                raise SystemExit(f"error: NDK llvm-objcopy not found: {objcopy}")
            run([objcopy, "--strip-unneeded", native / "libsystemnnn.so", packed_lib])
            if native_mode == "rust" and linkage == "static":
                verify_rust_single_library(packed_lib, ndk_path)
        shutil.copytree(PLAYER / "res", stage / "res")
        shutil.copyfile(manifest, stage / "AndroidManifest.xml")
        licenses = stage / "assets/licenses"
        licenses.mkdir(parents=True)
        for source, name in ((ROOT / "LICENSE", "Emberfall-GPL-2.0-only.txt"),
                             (ROOT / "core/third_party/zlib/LICENSE", "zlib.txt"),
                             (ROOT / "core/third_party/libpng/LICENSE", "libpng.txt"),
                             (codec / "source/COPYING.LGPLv2.1", "ffmpeg-lgpl-2.1.txt"),
                             (ANDROID / "app/assets/licenses/VNTranslationTools-MIT.txt", "VNTranslationTools-MIT.txt")):
            shutil.copyfile(source, licenses / name)
        # The Rust license manifest is derived from Cargo.lock and the local
        # cargo registry for both native modes, so it always matches the
        # dependencies of the shipped library (generation failure aborts).
        rust_licenses = licenses / "rust-licenses.txt"
        run([sys.executable, ANDROID / "gen_rust_licenses.py", "--output", rust_licenses])
        if not rust_licenses.is_file():
            raise SystemExit("error: gen_rust_licenses.py did not produce assets/licenses/rust-licenses.txt")
        (licenses / "emberfall-source.txt").write_text(
            "Copyright (c) 2026 PorisRora\n"
            "Emberfall original code: GPL-2.0-only.\n"
            "The C++ core and the Rust glue layer (crates/: JNI shims, safe FFI\n"
            "wrappers, wgpu renderer) are Emberfall original code under the same\n"
            "license; third-party Rust crates are listed in rust-licenses.txt.\n"
            "Source and build instructions: https://github.com/PorisRora/SystemNNN-Emberfall\n",
            encoding="utf-8")
        linked = "statically linked into libsystemnnn.so" if linkage == "static" else "dynamically linked"
        relinking = ("Static relinking: https://github.com/PorisRora/SystemNNN-Emberfall/blob/main/platform/android/tyn/README.md\n"
                     if linkage == "static" else "")
        if native_mode == "rust" and linkage == "static":
            relinking += "Rebuild: python3 platform/android/build_player.py --native rust --movie-codec-linkage static\n"
        (licenses / "ffmpeg-source.txt").write_text(
            f"FFmpeg {MOVIE_CODEC_VERSION} (LGPL 2.1 or later) is {linked}.\n"
            f"Unmodified source: https://codeload.github.com/FFmpeg/FFmpeg/tar.gz/refs/tags/n{MOVIE_CODEC_VERSION}\n"
            "Build options: platform/android/build_movie_codec.sh (also packaged as ffmpeg-build.sh).\n"
            "Emberfall build instructions: https://github.com/PorisRora/SystemNNN-Emberfall/blob/main/platform/android/BUILDING.md\n"
            + relinking, encoding="utf-8")
        shutil.copyfile(ANDROID / "build_movie_codec.sh", licenses / "ffmpeg-build.sh")
        for source in ("stb_vorbis.c", "stb_image.h"):
            decoder = ROOT / "core/third_party/stb" / source
            terms = decoder.read_text(encoding="utf-8")
            (licenses / (decoder.stem + ".txt")).write_text(terms[terms.rindex("ALTERNATIVE A"):].removesuffix("*/\n"), encoding="utf-8")
        shutil.copytree(PLAYER / "java", stage / "java")
        shutil.copyfile(ANDROID / "app/java/com/tyranor/runtime/systemnnn/SjisTunnelDecoder.java", stage / "java/SjisTunnelDecoder.java")
        run([aapt2, "compile", "--dir", "res", "-o", "resources.zip"], stage)
        run([aapt2, "link", "-I", jar, "--manifest", "AndroidManifest.xml", "--auto-add-overlay", "-R", "resources.zip",
             "-A", "assets", "-o", "resources.apk"], stage)
        classes = stage / "classes"
        classes.mkdir()
        run([jdk["javac"], "-encoding", "UTF-8", "--release", "8", "-classpath", jar,
             "-d", classes, *sorted((stage / "java").rglob("*.java"))], stage)
        # One archive keeps the D8 command line within the Windows length limit.
        with zipfile.ZipFile(stage / "classes.jar", "w") as bundle:
            for item in sorted(classes.rglob("*.class")):
                bundle.write(item, item.relative_to(classes).as_posix())
        run([jdk["java"], "-cp", d8_jar, "com.android.tools.r8.D8", "--release", "--min-api", "26",
             "--lib", jar, "--output", "classes.zip", "classes.jar"], stage)
        with zipfile.ZipFile(stage / "resources.apk") as resources, zipfile.ZipFile(stage / "player.apk", "w") as apk, zipfile.ZipFile(stage / "classes.zip") as dex:
            for item in resources.infolist():
                apk.writestr(item.filename, resources.read(item), item.compress_type)
            apk.writestr("classes.dex", dex.read("classes.dex"), zipfile.ZIP_DEFLATED)
            apk.write(packed_lib, "lib/arm64-v8a/libsystemnnn.so", zipfile.ZIP_STORED)
            if linkage == "shared":
                for component in MOVIE_CODEC_LIBS:
                    lib = f"lib{component}.so"
                    apk.write(codec / "lib" / lib, "lib/arm64-v8a/" + lib, zipfile.ZIP_STORED)
        run([zipalign, "-P", "16", "-f", "4", "player.apk", "aligned.apk"], stage)
        ensure_signing_key(jdk["keytool"], key_store, key_alias)
        signer = [jdk["java"], "-jar", apksigner_jar]
        run(signer + ["sign", "--ks", key_store, "--ks-key-alias", key_alias,
                      "--ks-pass", f"env:{SIGN_PASSWORD_ENV}", "--key-pass", f"env:{SIGN_PASSWORD_ENV}",
                      "--v1-signing-enabled", "false", "--out", "signed.apk", "aligned.apk"], stage)
        run(signer + ["verify", "--verbose", "signed.apk"], stage)
        run([zipalign, "-c", "-P", "16", "4", "signed.apk"], stage)
        final = (args.output or OUTPUT / apk_filename(version, linkage, native_mode)).resolve()
        final.parent.mkdir(parents=True, exist_ok=True)
        pending = final.with_suffix(".tmp")
        shutil.copyfile(stage / "signed.apk", pending)
        pending.replace(final)
        print(final)

if __name__ == "__main__":
    main()
