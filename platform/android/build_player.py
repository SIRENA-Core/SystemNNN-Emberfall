"""Build the TYN runtime APK from this checkout.

Windows hosts keep using WSL (Ubuntu) for FFmpeg/CMake and native Windows tools for
packaging; macOS and Linux hosts build with the local Android SDK/NDK toolchains.
"""
import argparse
import os
import shutil
import subprocess
import sys
import tempfile
import zipfile
from pathlib import Path
from xml.etree import ElementTree

from build_runtime import (
    ANDROID, FFMPEG_SOURCE, FFMPEG_SOURCE_SHA256, MOVIE_CODEC_LIBS, MOVIE_CODEC_VERSION,
    OUTPUT, PLAYER, ROOT, WINDOWS, build_cxx_native, build_rust_native, linux, prepare_movie_codec,
    resolve_ndk, resolve_sdk, run, strip_native_library, verify_rust_single_library,
    verify_single_library, version_numbers, windows_local_root,
)

PACKAGE = "com.tyranor.runtime.systemnnn"
SIGN_STORE_ENV = "EMBERFALL_SIGN_STORE"
SIGN_PASSWORD_ENV = "EMBERFALL_SIGN_PASSWORD"
SIGN_ALIAS_ENV = "EMBERFALL_SIGN_ALIAS"
DEFAULT_SIGN_ALIAS = "emberfall"
LEGACY_SIGN_ALIAS = "emberfall-debug"

def apk_filename(version, linkage, native_mode="cxx"):
    suffix = "-single" if linkage == "static" else ""
    rust = "-rust" if native_mode == "rust" else ""
    return f"SystemNNN-Emberfall-{version}{rust}{suffix}-arm64.apk"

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
        ndk_path = None
    else:
        ndk_path = resolve_ndk(sdk)
        ndk = str(ndk_path)

    key_store, key_alias = resolve_signing(jdk)

    aapt2 = bt / ("aapt2.exe" if WINDOWS else "aapt2")
    zipalign = bt / ("zipalign.exe" if WINDOWS else "zipalign")
    d8_jar = bt / "lib/d8.jar"
    apksigner_jar = bt / "lib/apksigner.jar"
    for path in (aapt2, zipalign, d8_jar, apksigner_jar):
        if not path.is_file():
            raise SystemExit(f"error: required Android build-tool file not found: {path}")

    codec = prepare_movie_codec(linkage, ndk, wsl, backend=native_mode)
    print(f"native mode: {native_mode}", flush=True)
    if native_mode == "rust":
        native = OUTPUT / ("rust-arm64-static" if linkage == "static" else "rust-arm64")
        build_rust_native(native, sdk, ndk_path, codec, linkage)
    else:
        native = OUTPUT / "native-arm64"
        build_cxx_native(native, ndk, codec, linkage, wsl)

    if WINDOWS:
        local.mkdir(parents=True, exist_ok=True)
        temp = tempfile.TemporaryDirectory(prefix="player-", dir=local)
    else:
        temp = tempfile.TemporaryDirectory(prefix="emberfall-player-", dir=OUTPUT)
    with temp as tmp:
        stage = Path(tmp)
        packed_lib = native / "libsystemnnn-package.so"
        if WINDOWS:
            strip_native_library(native / "libsystemnnn.so", packed_lib, ndk, wsl)
        else:
            strip_native_library(native / "libsystemnnn.so", packed_lib, ndk_path)
            if linkage == "static":
                verify_single_library(packed_lib, ndk_path)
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
