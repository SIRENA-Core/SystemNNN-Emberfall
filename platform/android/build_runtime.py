"""Build and strip the ARM64 libsystemnnn.so native runtime library.

Shared by the local player APK builder (build_player.py) and the standalone
single-library entry point. The standalone entry always links FFmpeg statically
and never builds APKs or reads signing configuration.
"""
import argparse
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
from pathlib import Path

ANDROID = Path(__file__).resolve().parent
ROOT = ANDROID.parents[1]
PLAYER = ANDROID / "player"
OUTPUT = ROOT / "build/tyranor"
RUNTIME_OUTPUT = ROOT / "build/native-runtime"
MOVIE_CODEC_VERSION = "8.1.3"
MOVIE_CODEC_LIBS = ("avformat", "avcodec", "swscale", "swresample", "avutil")
FFMPEG_SOURCE = f"ffmpeg-{MOVIE_CODEC_VERSION}-source.tar.gz"
FFMPEG_SOURCE_URL = f"https://codeload.github.com/FFmpeg/FFmpeg/tar.gz/refs/tags/n{MOVIE_CODEC_VERSION}"
FFMPEG_SOURCE_SHA256 = "09f990289327d3ebfedf4fc15cae3f884a65dab7a5aac7bbb5b01ff83900efd9"
FFMPEG_CACHE_MARKER = ".emberfall-cache-key"
ABI = "arm64-v8a"
ANDROID_API = "26"
NDK_VERIFIED_REVISION = "28.0.13004108"
RUST_VERSION = "1.96.0"
CARGO_NDK_VERSION = "4.1.2"
RUST_TARGET = "aarch64-linux-android"
WINDOWS = os.name == "nt"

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

def version_numbers(name):
    return tuple(int(part) for part in re.findall(r"\d+", name))

def ensure_ffmpeg_archive(output=OUTPUT):
    output = Path(output)
    output.mkdir(parents=True, exist_ok=True)
    archive = output / FFMPEG_SOURCE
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

def ndk_revision(ndk):
    properties = Path(ndk) / "source.properties"
    try:
        lines = properties.read_text(encoding="utf-8", errors="replace").splitlines()
    except OSError:
        return Path(ndk).name
    for line in lines:
        key, separator, value = line.partition("=")
        if separator and key.strip() == "Pkg.Revision":
            return value.strip()
    return Path(ndk).name

def ndk_identity(ndk):
    path = Path(ndk)
    try:
        path = path.resolve()
    except OSError:
        pass
    return f"{path}:{ndk_revision(ndk)}"

def ffmpeg_cache_key(archive, ndk, linkage, backend, abi=ABI, api=ANDROID_API):
    """Derive a cache key from every input that changes the FFmpeg prefix."""
    components = (
        ("source_sha256", sha256_file(archive)),
        ("script_sha256", sha256_file(ANDROID / "build_movie_codec.sh")),
        ("ndk", ndk_identity(ndk)),
        ("abi", abi),
        ("api", api),
        ("linkage", linkage),
        ("backend", backend),
    )
    payload = "".join(f"{name}={value}\n" for name, value in components)
    return hashlib.sha256(payload.encode("utf-8")).hexdigest()

def movie_codec_prefix(output, key):
    return Path(output) / "movie-codec-arm64" / key

def movie_codec_required_files(codec, linkage):
    suffix = ".a" if linkage == "static" else ".so"
    files = [codec / "include/libavcodec/avcodec.h", codec / "source/COPYING.LGPLv2.1"]
    files.extend(codec / "lib" / f"lib{name}{suffix}" for name in MOVIE_CODEC_LIBS)
    return files

def movie_codec_cache_ready(codec, key, linkage):
    marker = codec / FFMPEG_CACHE_MARKER
    try:
        if marker.read_text(encoding="utf-8").strip() != key:
            return False
    except OSError:
        return False
    return all(path.is_file() for path in movie_codec_required_files(codec, linkage))

def prepare_movie_codec(linkage, ndk, wsl=None, backend="cxx", output=OUTPUT):
    """Return the keyed FFmpeg prefix, building it only on a cache miss."""
    if linkage not in ("shared", "static"):
        raise SystemExit(f"error: FFmpeg linkage must be shared or static, got {linkage}")
    if backend not in ("cxx", "rust"):
        raise SystemExit(f"error: native backend must be cxx or rust, got {backend}")
    archive = ensure_ffmpeg_archive(output)
    key = ffmpeg_cache_key(archive, ndk, linkage, backend)
    codec = movie_codec_prefix(output, key)
    if movie_codec_cache_ready(codec, key, linkage):
        return codec
    marker = codec / FFMPEG_CACHE_MARKER
    if marker.exists():
        marker.unlink()
    if WINDOWS:
        run(wsl + ["bash", linux(ANDROID / "build_movie_codec.sh").as_posix(),
                   linux(archive).as_posix(), ndk, linux(codec).as_posix(), linkage])
    else:
        run(["bash", ANDROID / "build_movie_codec.sh", archive, ndk, codec, linkage])
    missing = [path for path in movie_codec_required_files(codec, linkage) if not path.is_file()]
    if missing:
        raise SystemExit(f"error: FFmpeg build did not produce required files: {missing}")
    pending = marker.with_name(marker.name + ".tmp")
    pending.write_text(key + "\n", encoding="utf-8")
    pending.replace(marker)
    return codec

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
        raise SystemExit(
            f"error: Android NDK not found under {root}; install NDK {NDK_VERIFIED_REVISION} or set SYSTEMNNN_NDK"
        )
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
    for numbers, entry in candidates:
        if entry.name == NDK_VERIFIED_REVISION or ndk_revision(entry) == NDK_VERIFIED_REVISION:
            return entry
    for major in (28, 27):
        for numbers, entry in candidates:
            if numbers[0] == major:
                return entry
    return candidates[0][1]

def ndk_llvm_bin(ndk):
    ndk = Path(ndk)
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

def resolve_cmake():
    found = shutil.which("cmake")
    if not found:
        raise SystemExit("error: cmake not found on PATH; install CMake 3.22 or newer")
    return Path(found)

def rust_cargo():
    cargo = os.getenv("CARGO") or shutil.which("cargo")
    if not cargo:
        raise SystemExit("error: cargo not found on PATH; install Rust 1.96 and cargo-ndk")
    return cargo

def check_rust_toolchain(cargo):
    """Verify the pinned Rust toolchain, cargo-ndk and Android target."""
    rustc = os.getenv("RUSTC") or shutil.which("rustc")
    if not rustc:
        raise SystemExit(f"error: rustc not found on PATH; install Rust {RUST_VERSION}")
    result = subprocess.run([str(rustc), "--version"], capture_output=True, text=True)
    if result.returncode != 0:
        raise SystemExit(f"error: rustc --version failed: {result.stderr.strip()}")
    match = re.search(r"\brustc\s+(\S+)", result.stdout)
    found = match.group(1) if match else result.stdout.strip()
    if found != RUST_VERSION:
        raise SystemExit(f"error: Rust {RUST_VERSION} is required, found rustc {found}")
    probe = subprocess.run([str(cargo), "ndk", "--version"], capture_output=True, text=True)
    if probe.returncode != 0:
        raise SystemExit(
            "error: cargo-ndk is required for --native rust; install it with `cargo install cargo-ndk`"
            + (f" ({probe.stderr.strip()})" if probe.stderr.strip() else "")
        )
    match = re.search(r"\b(\d+(?:\.\d+)+)\b", probe.stdout + " " + probe.stderr)
    found = match.group(1) if match else (probe.stdout + probe.stderr).strip()
    if found != CARGO_NDK_VERSION:
        raise SystemExit(f"error: cargo-ndk {CARGO_NDK_VERSION} is required, found {found}")
    rustup = shutil.which("rustup")
    if not rustup:
        raise SystemExit(
            f"error: rustup not found on PATH; cannot verify the {RUST_TARGET} target is installed"
        )
    targets = subprocess.run([rustup, "target", "list", "--installed"], capture_output=True, text=True)
    if targets.returncode != 0:
        raise SystemExit(f"error: rustup target list --installed failed: {targets.stderr.strip()}")
    if RUST_TARGET not in targets.stdout.split():
        raise SystemExit(
            f"error: Rust target {RUST_TARGET} is not installed; run `rustup target add {RUST_TARGET}`"
        )

def build_rust_native(native, sdk, ndk, codec, linkage):
    """Build the Rust cdylib using the same FFmpeg layout as the APK."""
    if WINDOWS:
        raise SystemExit("error: --native rust requires a non-Windows host (cargo-ndk)")
    cargo = rust_cargo()
    check_rust_toolchain(cargo)
    env = os.environ.copy()
    env["ANDROID_HOME"] = str(sdk)
    env["ANDROID_SDK_ROOT"] = str(sdk)
    env["ANDROID_NDK_HOME"] = str(ndk)
    env["ANDROID_NDK_ROOT"] = str(ndk)
    env["NDK_HOME"] = str(ndk)
    env["EMBERFALL_MOVIE_CODEC_ROOT"] = str(codec)
    env["EMBERFALL_MOVIE_CODEC_LINKAGE"] = linkage
    run([cargo, "ndk", "-t", ABI, "-P", ANDROID_API, "build", "--locked", "--release",
         "-p", "emberfall-android"], cwd=ROOT, env=env)
    target = env.get("CARGO_TARGET_DIR") or env.get("CARGO_BUILD_TARGET_DIR") or "target"
    built = ROOT / target / f"{RUST_TARGET}/release/libsystemnnn.so"
    if not built.is_file():
        raise SystemExit(f"error: Rust cdylib not found at {built}")
    native.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(built, native / "libsystemnnn.so")

def build_cxx_native(native, ndk, codec, linkage, wsl=None):
    """Configure and build the baseline C++ JNI library with CMake."""
    if WINDOWS:
        run(wsl + ["cmake", "-S", linux(PLAYER).as_posix(), "-B", linux(native).as_posix(),
                   "-DCMAKE_TOOLCHAIN_FILE=" + ndk + "/build/cmake/android.toolchain.cmake",
                   "-DANDROID_ABI=" + ABI, "-DANDROID_PLATFORM=android-" + ANDROID_API,
                   "-DANDROID_STL=c++_static", "-DCMAKE_BUILD_TYPE=Release",
                   "-DMOVIE_CODEC_ROOT=" + linux(codec).as_posix(), "-DMOVIE_CODEC_LINKAGE=" + linkage])
        run(wsl + ["cmake", "--build", linux(native).as_posix(), "--parallel", "6", "--target", "systemnnn"])
    else:
        cmake = resolve_cmake()
        run([cmake, "-S", PLAYER, "-B", native,
             "-DCMAKE_TOOLCHAIN_FILE=" + str(Path(ndk) / "build/cmake/android.toolchain.cmake"),
             "-DANDROID_ABI=" + ABI, "-DANDROID_PLATFORM=android-" + ANDROID_API,
             "-DANDROID_STL=c++_static", "-DCMAKE_BUILD_TYPE=Release",
             "-DMOVIE_CODEC_ROOT=" + str(codec), "-DMOVIE_CODEC_LINKAGE=" + linkage])
        run([cmake, "--build", native, "--parallel", "6", "--target", "systemnnn"])

def strip_native_library(source, destination, ndk, wsl=None):
    """Strip symbols with the NDK llvm-objcopy."""
    if WINDOWS:
        objcopy = wsl_ndk_tool(wsl, ndk, "llvm-objcopy")
        run(wsl + [objcopy, "--strip-unneeded",
                   linux(Path(source)).as_posix(), linux(Path(destination)).as_posix()])
        return
    objcopy = ndk_llvm_bin(Path(ndk)) / "llvm-objcopy"
    if not objcopy.is_file():
        raise SystemExit(f"error: NDK llvm-objcopy not found: {objcopy}")
    run([objcopy, "--strip-unneeded", source, destination])

def verify_single_library(library, ndk):
    """Reject split FFmpeg or libc++_shared dependencies in a single-library build."""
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
        raise SystemExit(f"error: single-library build requires extra libraries: {unexpected}")

# Backward-compatible name for the former Rust-only single-library check.
verify_rust_single_library = verify_single_library

def player_version():
    """Read versionName from the player manifest as release metadata only."""
    manifest = PLAYER / "AndroidManifest.xml"
    try:
        text = manifest.read_text(encoding="utf-8", errors="replace")
    except OSError as exc:
        raise SystemExit(f"error: cannot read player version from {manifest}: {exc}")
    match = re.search(r'android:versionName="([^"]+)"', text)
    if not match or not match.group(1).strip():
        raise SystemExit(f"error: AndroidManifest.xml has no android:versionName: {manifest}")
    return match.group(1).strip()

def source_commit():
    """Return the 40-character lowercase source commit from GITHUB_SHA or git HEAD."""
    sha = os.getenv("GITHUB_SHA", "").strip()
    if sha:
        if re.fullmatch(r"[0-9a-f]{40}", sha):
            return sha
        raise SystemExit(f"error: GITHUB_SHA must be a 40-character lowercase hex commit, got {sha!r}")
    try:
        result = subprocess.run(["git", "-C", str(ROOT), "rev-parse", "HEAD"],
                                capture_output=True, text=True)
    except OSError as exc:
        raise SystemExit(f"error: cannot run git to resolve the source commit: {exc}")
    value = result.stdout.strip()
    if result.returncode == 0 and re.fullmatch(r"[0-9a-f]{40}", value):
        return value
    raise SystemExit("error: cannot determine source commit; set GITHUB_SHA or build from a git checkout")

def cmake_version():
    result = subprocess.run([str(resolve_cmake()), "--version"], capture_output=True, text=True)
    match = re.search(r"cmake version\s+(\S+)", result.stdout)
    if result.returncode != 0 or not match:
        raise SystemExit(f"error: cannot determine CMake version: {(result.stderr or result.stdout).strip()}")
    return match.group(1)

def rust_toolchain_versions(cargo):
    rustc = os.getenv("RUSTC") or shutil.which("rustc")
    if not rustc:
        raise SystemExit(f"error: rustc not found on PATH; install Rust {RUST_VERSION}")
    result = subprocess.run([str(rustc), "--version"], capture_output=True, text=True)
    match = re.search(r"\brustc\s+(\S+)", result.stdout)
    if result.returncode != 0 or not match:
        raise SystemExit(f"error: rustc --version failed: {(result.stderr or result.stdout).strip()}")
    probe = subprocess.run([str(cargo), "ndk", "--version"], capture_output=True, text=True)
    combined = probe.stdout + " " + probe.stderr
    probe_match = re.search(r"\b(\d+(?:\.\d+)+)\b", combined)
    if probe.returncode != 0 or not probe_match:
        raise SystemExit(f"error: cargo ndk --version failed: {combined.strip()}")
    return match.group(1), probe_match.group(1)

def relative_repo_path(path):
    try:
        return Path(path).resolve().relative_to(ROOT.resolve()).as_posix()
    except (OSError, ValueError):
        return Path(path).name

def write_build_info(backend, ndk, codec, final, unstripped, build_dir):
    """Write machine-readable build metadata outside dist/."""
    build_dir = Path(build_dir)
    cache_key = Path(codec).name
    if not re.fullmatch(r"[0-9a-f]{64}", cache_key):
        archive = ensure_ffmpeg_archive()
        cache_key = ffmpeg_cache_key(archive, ndk, "static", backend)
    final = Path(final)
    info = {
        "schema": 1,
        "backend": backend,
        "abi": ABI,
        "api": ANDROID_API,
        "linkage": "static",
        "ffmpeg_version": MOVIE_CODEC_VERSION,
        "ffmpeg_source_sha256": FFMPEG_SOURCE_SHA256,
        "ffmpeg_script_sha256": sha256_file(ANDROID / "build_movie_codec.sh"),
        "ffmpeg_cache_key": cache_key,
        "ndk_revision": ndk_revision(ndk),
        "source_commit": source_commit(),
        "player_version": player_version(),
        "artifact": {
            "filename": final.name,
            "size_bytes": final.stat().st_size,
            "sha256": sha256_file(final),
            "build_dir_relative": relative_repo_path(build_dir),
            "stripped_relative": relative_repo_path(Path(build_dir) / "libsystemnnn-stripped.so"),
            "unstripped_relative": relative_repo_path(unstripped),
        },
    }
    if backend == "cxx":
        info["cmake_version"] = cmake_version()
    else:
        rustc_version, cargo_ndk_version = rust_toolchain_versions(rust_cargo())
        info["rustc_version"] = rustc_version
        info["cargo_ndk_version"] = cargo_ndk_version
    path = build_dir / "build-info.json"
    pending = path.with_name(path.name + ".tmp")
    try:
        pending.write_text(json.dumps(info, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
        pending.replace(path)
    except OSError as exc:
        try:
            if pending.exists():
                pending.unlink()
        except OSError:
            pass
        raise SystemExit(f"error: cannot write build info {path}: {exc}")
    return path

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--native", choices=("cxx", "rust"), required=True,
                        help="native backend used to build libsystemnnn.so")
    parser.add_argument("--dist", type=Path, default=ROOT / "dist",
                        help="output directory for the stripped libsystemnnn.so (default: repository dist/)")
    args = parser.parse_args()
    if WINDOWS:
        raise SystemExit("error: standalone runtime builds require a POSIX host")
    native_mode = args.native
    linkage = "static"
    sdk = resolve_sdk()
    ndk = resolve_ndk(sdk)
    if native_mode == "rust":
        check_rust_toolchain(rust_cargo())
    print(f"native mode: {native_mode}", flush=True)
    codec = prepare_movie_codec(linkage, ndk, backend=native_mode)
    build_dir = RUNTIME_OUTPUT / f"{native_mode}-arm64-static"
    build_dir.mkdir(parents=True, exist_ok=True)
    if native_mode == "rust":
        build_rust_native(build_dir, sdk, ndk, codec, linkage)
    else:
        build_cxx_native(build_dir, ndk, codec, linkage)
    unstripped = build_dir / "libsystemnnn.so"
    if not unstripped.is_file():
        raise SystemExit(f"error: native library not found at {unstripped}")
    stripped = build_dir / "libsystemnnn-stripped.so"
    strip_native_library(unstripped, stripped, ndk)
    verify_single_library(stripped, ndk)
    dist = args.dist.expanduser()
    if not dist.is_absolute():
        dist = Path.cwd() / dist
    dist = dist.resolve()
    dist.mkdir(parents=True, exist_ok=True)
    final = dist / "libsystemnnn.so"
    pending = final.with_suffix(".tmp")
    try:
        shutil.copyfile(stripped, pending)
        pending.replace(final)
    finally:
        if pending.exists():
            pending.unlink()
    write_build_info(native_mode, ndk, codec, final, unstripped, build_dir)
    print(f"native backend: {native_mode}")
    print(f"ndk: {ndk} (Pkg.Revision {ndk_revision(ndk)})")
    print(f"ffmpeg cache: {codec}")
    print(f"stripped library: {final}")
    print(f"unstripped library: {unstripped}")

if __name__ == "__main__":
    main()
