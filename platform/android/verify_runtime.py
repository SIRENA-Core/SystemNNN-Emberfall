#!/usr/bin/env python3
"""Verify the single-library Android runtime and manage release materials.

Modes:
  --library PATH
      Check one libsystemnnn.so: ELF64/little-endian/ET_DYN/AArch64, PT_LOAD
      16 KB alignment, exact DT_NEEDED whitelist and the JNI contract.
  --dist DIR --verify-dist
      Check a release dist directory without using build outputs or
      build-info.json: exact three-file whitelist (regular files, no symlinks),
      SHA256SUMS and runtime.md, then re-run every library check.
  --dist DIR --write-release --backend {cxx,rust} [--build-info PATH]
  [--test-result TEXT]... [--commit SHA] [--version VERSION]
      Verify dist/libsystemnnn.so and write SHA256SUMS and runtime.md from the
      final delivered bytes. Existing extra entries in dist are rejected.

The ELF checks use the Android NDK llvm-readelf and llvm-nm from --ndk,
SYSTEMNNN_NDK, or the Android SDK auto-detection used by build_runtime.py.
"""
import argparse
import hashlib
import json
import os
import re
import shutil
import stat
import struct
import subprocess
import sys
from pathlib import Path

ANDROID = Path(__file__).resolve().parent
ROOT = ANDROID.parents[1]
if str(ANDROID) not in sys.path:
    sys.path.insert(0, str(ANDROID))
import build_runtime  # noqa: E402

CONTRACT = ANDROID / "verify" / "systemnnn_jni_contract.json"
DIST_FILES = ("libsystemnnn.so", "SHA256SUMS", "runtime.md")
ALLOWED_NEEDED = (
    "libm.so",
    "libandroid.so",
    "libjnigraphics.so",
    "liblog.so",
    "libdl.so",
    "libc.so",
)
ALLOWED_NEEDED_SET = frozenset(ALLOWED_NEEDED)
FFMPEG_NEEDED_PREFIXES = (
    "libavformat",
    "libavcodec",
    "libswscale",
    "libswresample",
    "libavutil",
)
LEGACY_JAVA_SYMBOLS = (
    "Java_com_tyranor_runtime_systemnnn_NativeGame_compositeScreenLayer",
    "Java_com_tyranor_runtime_systemnnn_NativeGame_copyStoryFrame",
    "Java_com_tyranor_runtime_systemnnn_NativeGame_detectPcSystemSaveVersion",
    "Java_com_tyranor_runtime_systemnnn_NativeGame_pcSystemSaveFormat",
    "Java_com_tyranor_runtime_systemnnn_NativeGame_pcSystemSaveVersions",
    "Java_com_tyranor_runtime_systemnnn_NativeGame_releaseScreenLayer",
    "Java_com_tyranor_runtime_systemnnn_NativeGame_takeScreenLayer",
)
SMOKE_JAVA_SYMBOLS = (
    "Java_com_emberfall_smoke_Smoke_nativeAbiVersion",
    "Java_com_emberfall_smoke_Smoke_nativeRuntimeProbe",
)
GITHUB_REPO = "https://github.com/SIRENA-Core/SystemNNN-Emberfall"
RELEASE_SOURCE_FILES = (
    "LICENSE",
    "THIRD_PARTY_NOTICES.md",
    "platform/android/build_movie_codec.sh",
    "platform/android/tyn/README.md",
    "platform/android/gen_rust_licenses.py",
    "core/third_party/zlib/LICENSE",
    "core/third_party/libpng/LICENSE",
    "core/third_party/stb/stb_vorbis.c",
    "core/third_party/stb/stb_image.h",
    "platform/android/app/assets/licenses/VNTranslationTools-MIT.txt",
)
LOCAL_PATH_RE = re.compile(
    r"(?<![\w:/])/(?:Users|Volumes|home|private|tmp|var|opt|mnt|root|workspace|runner|"
    r"Applications|System|Library|data|sdcard)(?:/[^\s)\]`\"'<>]*)?"
)
WINDOWS_PATH_RE = re.compile(r"(?<![A-Za-z0-9_])[A-Za-z]:\\[^\s)\]`\"'<>]*")


class VerifyError(Exception):
    pass


def fail(message):
    raise VerifyError(message)


def tool_error_text(proc, tool):
    detail = (proc.stderr or proc.stdout).strip().splitlines()
    return f"{tool} failed: {detail[0] if detail else f'exit {proc.returncode}'}"


def run_tool(args, label):
    try:
        proc = subprocess.run(
            [str(arg) for arg in args],
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )
    except OSError as exc:
        fail(f"cannot run {Path(str(args[0])).name}: {exc}")
    if proc.returncode != 0:
        fail(f"{label}: {tool_error_text(proc, Path(str(args[0])).name)}")
    return proc.stdout


def resolve_ndk_dir(explicit):
    if explicit is not None:
        ndk = Path(explicit).expanduser()
        if not ndk.is_dir():
            fail(f"Android NDK not found: {ndk}")
        try:
            ndk = ndk.resolve()
        except OSError:
            pass
    else:
        try:
            if os.getenv("SYSTEMNNN_NDK"):
                ndk = build_runtime.resolve_ndk(Path("."))
            else:
                ndk = build_runtime.resolve_ndk(build_runtime.resolve_sdk())
        except SystemExit as exc:
            fail(f"{exc} (pass --ndk PATH or set SYSTEMNNN_NDK)")
    try:
        bin_dir = build_runtime.ndk_llvm_bin(ndk)
    except SystemExit as exc:
        fail(str(exc))
    for tool in ("llvm-readelf", "llvm-nm"):
        if not (bin_dir / tool).is_file():
            fail(f"missing NDK tool {tool} under {bin_dir}")
    return Path(ndk)


def ndk_tools(ndk):
    try:
        bin_dir = build_runtime.ndk_llvm_bin(ndk)
    except SystemExit as exc:
        fail(str(exc))
    readelf = bin_dir / "llvm-readelf"
    nm = bin_dir / "llvm-nm"
    for tool in (readelf, nm):
        if not tool.is_file():
            fail(f"missing NDK tool {tool.name} under {bin_dir}")
    return readelf, nm


def check_elf_bytes(path, size):
    if size < 64:
        fail(f"{path.name}: file is too small to be an ELF64 shared library ({size} bytes)")
    try:
        with open(path, "rb") as handle:
            header = handle.read(64)
    except OSError as exc:
        fail(f"cannot read {path.name}: {exc}")
    if len(header) < 64 or header[:4] != b"\x7fELF":
        fail(f"{path.name}: missing ELF magic")
    if header[4] != 2:
        fail(f"{path.name}: not ELF64 (EI_CLASS={header[4]})")
    if header[5] != 1:
        fail(f"{path.name}: not little-endian ELF (EI_DATA={header[5]})")
    e_type = struct.unpack_from("<H", header, 16)[0]
    if e_type != 3:
        fail(f"{path.name}: not an ET_DYN shared object (e_type={e_type})")
    e_machine = struct.unpack_from("<H", header, 18)[0]
    if e_machine != 183:
        fail(f"{path.name}: ELF machine is not AArch64 (e_machine={e_machine})")
    e_phoff = struct.unpack_from("<Q", header, 32)[0]
    e_shoff = struct.unpack_from("<Q", header, 40)[0]
    e_phentsize = struct.unpack_from("<H", header, 54)[0]
    e_phnum = struct.unpack_from("<H", header, 56)[0]
    e_shentsize = struct.unpack_from("<H", header, 58)[0]
    e_shnum = struct.unpack_from("<H", header, 60)[0]
    if e_phentsize == 0 or e_phnum == 0 or e_phoff + e_phnum * e_phentsize > size:
        fail(f"{path.name}: corrupt or truncated ELF program header table")
    if e_shnum != 0 and (e_shentsize == 0 or e_shoff + e_shnum * e_shentsize > size):
        fail(f"{path.name}: corrupt or truncated ELF section header table")


def parse_elf_header(text, label):
    fields = {}
    for line in text.splitlines():
        if ":" not in line:
            continue
        key, _, value = line.partition(":")
        key = key.strip()
        if key and key not in fields:
            fields[key] = value.strip()
    class_value = fields.get("Class", "")
    if class_value != "ELF64":
        fail(f"{label}: llvm-readelf reports Class {class_value!r}, expected ELF64")
    data_value = fields.get("Data", "")
    if "2's complement, little endian" not in data_value:
        fail(f"{label}: llvm-readelf reports Data {data_value!r}, expected little endian")
    type_value = fields.get("Type", "")
    if not re.match(r"DYN\b", type_value):
        fail(f"{label}: llvm-readelf reports Type {type_value!r}, expected DYN shared object")
    machine = fields.get("Machine", "")
    if not re.match(r"AArch64\b", machine):
        fail(f"{label}: llvm-readelf reports Machine {machine!r}, expected AArch64")


def parse_load_aligns(text, label):
    aligns = []
    for line in text.splitlines():
        parts = line.split()
        if parts and parts[0] == "LOAD":
            if len(parts) < 2:
                fail(f"{label}: malformed PT_LOAD program header")
            aligns.append(parts[-1].lower())
    if not aligns:
        fail(f"{label}: no PT_LOAD program headers found")
    bad = [align for align in aligns if align not in ("0x4000", "0x10000")]
    if bad:
        fail(
            f"{label}: every PT_LOAD segment must be aligned to 0x4000 or 0x10000, "
            f"got {', '.join(bad)}"
        )
    return aligns


def check_needed(needed, label):
    if not needed:
        fail(f"{label}: no DT_NEEDED entries found")
    missing = sorted(ALLOWED_NEEDED_SET - set(needed))
    duplicates = sorted({name for name in needed if needed.count(name) > 1})
    ffmpeg = sorted({name for name in needed if name.startswith(FFMPEG_NEEDED_PREFIXES)})
    cpp_shared = sorted({name for name in needed if name.startswith("libc++_shared")})
    sdl = sorted({name for name in needed if name.lower().startswith("libsdl")})
    unexpected = []
    for name in needed:
        if name in ALLOWED_NEEDED_SET or name in ffmpeg or name in cpp_shared or name in sdl:
            continue
        if name not in unexpected:
            unexpected.append(name)
    errors = []
    if ffmpeg:
        errors.append(
            "forbidden dynamic FFmpeg dependencies (FFmpeg must be statically linked): "
            + ", ".join(ffmpeg)
        )
    if cpp_shared:
        errors.append(
            "forbidden libc++_shared.so dependency (use the static C++ runtime): "
            + ", ".join(cpp_shared)
        )
    if sdl:
        errors.append("forbidden SDL dependency: " + ", ".join(sdl))
    if unexpected:
        errors.append("undeclared dynamic dependencies: " + ", ".join(unexpected))
    if missing:
        errors.append("missing required system dependencies: " + ", ".join(missing))
    if duplicates:
        errors.append("duplicate DT_NEEDED entries: " + ", ".join(duplicates))
    if errors:
        fail(f"{label}: " + "; ".join(errors))
    return list(needed)


def load_contract():
    try:
        data = json.loads(CONTRACT.read_text(encoding="utf-8"))
    except (OSError, ValueError) as exc:
        fail(f"cannot read JNI contract {CONTRACT}: {exc}")
    classes = data.get("classes") if isinstance(data, dict) else None
    if not isinstance(classes, dict):
        fail("JNI contract is missing classes")
    required = set()
    tyn_required = set()
    for class_name, cls in classes.items():
        if not isinstance(cls, dict) or not isinstance(cls.get("native_methods"), list):
            fail(f"JNI contract class {class_name} has no native_methods list")
        for method in cls["native_methods"]:
            symbol = method.get("jni_symbol") if isinstance(method, dict) else None
            if not isinstance(symbol, str) or not symbol.startswith("Java_com_tyranor_"):
                fail(f"JNI contract class {class_name} has invalid jni_symbol: {symbol!r}")
            if method.get("emberfall_current") is True:
                required.add(symbol)
                if method.get("tyn_host") is True:
                    tyn_required.add(symbol)
    if not required:
        fail("JNI contract has no emberfall_current native methods")
    return required, tyn_required


def defined_dynamic_symbols(nm, library, label):
    output = run_tool([nm, "-D", "--defined-only", library], label)
    symbols = set()
    for line in output.splitlines():
        parts = line.split()
        if len(parts) < 2:
            continue
        if len(parts) >= 3 and parts[-2] in ("U", "u"):
            continue
        name = parts[-1].split("@", 1)[0]
        if name:
            symbols.add(name)
    return symbols


def check_jni(exports, required, tyn_required, label):
    missing = sorted(required - exports)
    java_exports = {name for name in exports if name.startswith("Java_")}
    legacy_allowed = set(LEGACY_JAVA_SYMBOLS)
    smoke_allowed = set(SMOKE_JAVA_SYMBOLS)
    allowed_extra = legacy_allowed | smoke_allowed
    extra = sorted(java_exports - required - allowed_extra)
    if missing or extra:
        problems = []
        if missing:
            problems.append(
                f"missing required JNI symbols ({len(missing)}): "
                + ", ".join(missing[:20])
                + (" ..." if len(missing) > 20 else "")
            )
        if extra:
            tyranor = [name for name in extra if name.startswith("Java_com_tyranor_")]
            other = [name for name in extra if not name.startswith("Java_com_tyranor_")]
            if tyranor:
                problems.append(
                    f"undeclared Java_com_tyranor_* symbols ({len(tyranor)}): "
                    + ", ".join(tyranor[:20])
                    + (" ..." if len(tyranor) > 20 else "")
                )
            if other:
                problems.append(
                    f"unexpected Java_* symbols ({len(other)}): "
                    + ", ".join(other[:20])
                    + (" ..." if len(other) > 20 else "")
                )
        fail(f"{label}: JNI contract violation: " + "; ".join(problems))
    return {
        "required": len(required),
        "tyn_required": len(tyn_required),
        "java_exports": len(java_exports),
        "legacy_present": len(java_exports & legacy_allowed),
        "smoke_present": len(java_exports & smoke_allowed),
        "legacy_allowed": len(legacy_allowed),
        "smoke_allowed": len(smoke_allowed),
        "unexpected": 0,
    }


def read_comment_lines(readelf, library):
    try:
        proc = subprocess.run(
            [str(readelf), "-p", ".comment", str(library)],
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )
    except OSError:
        return []
    if proc.returncode != 0:
        return []
    lines = []
    for line in proc.stdout.splitlines():
        match = re.match(r"^\s*\[\s*[0-9a-fA-F]+\]\s*(.*?)\s*$", line)
        if match:
            lines.append(match.group(1))
    return lines


def parse_comment_toolchain(lines):
    clang = None
    linker = None
    rustc = None
    for line in lines:
        if linker is None and line.startswith("Linker:"):
            linker = line.split(":", 1)[1].strip()
        elif clang is None and "clang version" in line:
            clang = line.strip()
        elif rustc is None and line.startswith("rustc version"):
            rustc = line.strip()
    return clang, linker, rustc


def verify_library(library, ndk):
    path = Path(library)
    if not path.exists():
        fail(f"library not found: {path}")
    if not path.is_file():
        fail(f"library is not a regular file: {path}")
    try:
        size = path.stat().st_size
    except OSError as exc:
        fail(f"cannot stat {path.name}: {exc}")
    label = path.name
    check_elf_bytes(path, size)
    readelf, nm = ndk_tools(ndk)
    header_text = run_tool([readelf, "-h", "-W", path], label)
    parse_elf_header(header_text, label)
    program_text = run_tool([readelf, "-l", "-W", path], label)
    load_aligns = parse_load_aligns(program_text, label)
    dynamic_text = run_tool([readelf, "-d", "-W", path], label)
    needed = re.findall(r"\(NEEDED\)\s+Shared library:\s+\[([^\]]+)\]", dynamic_text)
    check_needed(needed, label)
    exports = defined_dynamic_symbols(nm, path, label)
    required, tyn_required = load_contract()
    jni = check_jni(exports, required, tyn_required, label)
    comment_lines = read_comment_lines(readelf, path)
    digest = build_runtime.sha256_file(path)
    return {
        "size": size,
        "sha256": digest,
        "load_aligns": load_aligns,
        "needed": needed,
        "comment": comment_lines,
        "jni": jni,
    }


def print_library_summary(info, label):
    aligns = sorted(set(info["load_aligns"]))
    print(
        "PASS ELF: ELF64 little-endian ET_DYN AArch64; "
        f"PT_LOAD align {', '.join(aligns)} ({len(info['load_aligns'])} segments)"
    )
    print(f"PASS NEEDED: {len(info['needed'])} system libraries ({', '.join(info['needed'])})")
    jni = info["jni"]
    print(
        f"PASS JNI: {jni['required']}/{jni['required']} required contract symbols "
        f"({jni['tyn_required']}/{jni['tyn_required']} TYN host), "
        f"{jni['java_exports']} Java exports, "
        f"{jni['legacy_present']}/{jni['legacy_allowed']} legacy + "
        f"{jni['smoke_present']}/{jni['smoke_allowed']} smoke allowed, "
        f"{jni['unexpected']} unexpected"
    )
    print(f"PASS library: {label} ({info['size']} bytes, sha256 {info['sha256']})")


def scan_dist_entries(dist):
    dist = Path(dist)
    if not dist.is_dir():
        fail(f"dist directory not found: {dist}")
    try:
        return list(os.scandir(dist))
    except OSError as exc:
        fail(f"cannot list dist directory {dist.name}: {exc}")


def require_regular_entry(entry):
    if entry.is_symlink():
        fail(f"dist entry must not be a symlink: {entry.name}")
    try:
        status = entry.stat(follow_symlinks=False)
    except OSError as exc:
        fail(f"cannot stat dist entry {entry.name}: {exc}")
    if not stat.S_ISREG(status.st_mode):
        fail(f"dist entry must be a regular file: {entry.name}")


def check_dist_exact(dist):
    entries = scan_dist_entries(dist)
    names = sorted(entry.name for entry in entries)
    expected = sorted(DIST_FILES)
    if names != expected:
        unexpected = [name for name in names if name not in expected]
        missing = [name for name in expected if name not in names]
        details = []
        if unexpected:
            details.append("unexpected: " + ", ".join(unexpected))
        if missing:
            details.append("missing: " + ", ".join(missing))
        fail(
            "dist entries must be exactly "
            + ", ".join(DIST_FILES)
            + " ("
            + "; ".join(details)
            + ")"
        )
    for entry in entries:
        require_regular_entry(entry)


def check_write_release_entries(dist):
    entries = scan_dist_entries(dist)
    allowed = set(DIST_FILES)
    unexpected = sorted(entry.name for entry in entries if entry.name not in allowed)
    if unexpected:
        fail(
            "dist contains unexpected entries before writing release files: "
            + ", ".join(unexpected)
            + " (allowed: "
            + ", ".join(DIST_FILES)
            + ")"
        )
    for entry in entries:
        require_regular_entry(entry)
    if not (Path(dist) / "libsystemnnn.so").is_file():
        fail("dist is missing libsystemnnn.so")


def validate_sha256sums(text, lib):
    if "\r" in text:
        fail("SHA256SUMS must use LF line endings")
    lines = text.splitlines()
    if len(lines) != 1 or not lines[0].strip():
        fail(
            "SHA256SUMS must contain exactly one line for libsystemnnn.so, "
            f"got {len(lines)} lines"
        )
    match = re.fullmatch(r"([0-9a-f]{64})  (libsystemnnn\.so)", lines[0])
    if not match:
        fail(
            "malformed SHA256SUMS line (expected '<64 lowercase hex>  libsystemnnn.so'): "
            + lines[0]
        )
    actual = build_runtime.sha256_file(lib)
    if actual != match.group(1):
        fail(
            f"SHA256SUMS digest does not match libsystemnnn.so: "
            f"listed {match.group(1)}, actual {actual}"
        )


def source_links(commit):
    base = f"{GITHUB_REPO}/blob/{commit}"
    return (
        ("source tree", f"{GITHUB_REPO}/tree/{commit}"),
        ("LICENSE", f"{base}/LICENSE"),
        ("THIRD_PARTY_NOTICES.md", f"{base}/THIRD_PARTY_NOTICES.md"),
        ("FFmpeg source", build_runtime.FFMPEG_SOURCE_URL),
        (
            "FFmpeg LGPL 2.1 license",
            f"https://github.com/FFmpeg/FFmpeg/blob/n{build_runtime.MOVIE_CODEC_VERSION}/COPYING.LGPLv2.1",
        ),
        ("build_movie_codec.sh", f"{base}/platform/android/build_movie_codec.sh"),
        ("static relink README", f"{base}/platform/android/tyn/README.md"),
        ("zlib license", f"{base}/core/third_party/zlib/LICENSE"),
        ("libpng license", f"{base}/core/third_party/libpng/LICENSE"),
        ("stb_vorbis", f"{base}/core/third_party/stb/stb_vorbis.c"),
        ("stb_image", f"{base}/core/third_party/stb/stb_image.h"),
        (
            "VNTranslationTools license",
            f"{base}/platform/android/app/assets/licenses/VNTranslationTools-MIT.txt",
        ),
        ("gen_rust_licenses.py", f"{base}/platform/android/gen_rust_licenses.py"),
    )


def runtime_field(text, key):
    values = re.findall(
        r"(?m)^" + re.escape(key) + r":[ \t]*(.*?)[ \t]*$", text
    )
    if not values:
        fail(f"runtime.md is missing the {key} field")
    if len(values) > 1:
        fail(f"runtime.md has more than one {key} field")
    value = values[0].strip()
    if not value:
        fail(f"runtime.md field {key} is empty")
    return value


def runtime_section(text, heading):
    match = re.search(
        r"(?ms)^## " + re.escape(heading) + r"[ \t]*\n(.*?)(?=^## |\Z)", text
    )
    if not match:
        fail(f"runtime.md is missing section '## {heading}'")
    body = match.group(1).strip()
    if not body:
        fail(f"runtime.md section '## {heading}' is empty")
    return body


def absolute_variants(path):
    variants = set()
    candidate = Path(path)
    try:
        variants.add(str(candidate.resolve()))
    except OSError:
        pass
    variants.add(os.path.abspath(str(candidate)))
    return {
        value
        for value in variants
        if value.startswith("/") or re.match(r"^[A-Za-z]:[\\/]", value)
    }


def check_no_local_paths(text, dist=None):
    paths = [ROOT, Path.cwd()]
    if dist is not None:
        paths.append(Path(dist))
    for path in paths:
        for variant in absolute_variants(path):
            if len(variant) > 1 and variant not in ("/", ".") and variant in text:
                fail(f"runtime.md leaks local absolute path: {variant}")
    if re.search(r"file://", text, re.IGNORECASE):
        fail("runtime.md must not contain file:// URIs")
    match = LOCAL_PATH_RE.search(text)
    if match:
        fail(f"runtime.md leaks local absolute path: {match.group(0)}")
    match = WINDOWS_PATH_RE.search(text)
    if match:
        fail(f"runtime.md leaks local absolute path: {match.group(0)}")


def validate_runtime_md(text, size, digest, dist=None):
    if "\r" in text:
        fail("runtime.md must use LF line endings")
    commit = runtime_field(text, "Source-Commit")
    if not re.fullmatch(r"[0-9a-f]{40}", commit):
        fail(
            "runtime.md Source-Commit must be a 40-character lowercase hex commit: "
            f"{commit!r}"
        )
    version = runtime_field(text, "Version")
    if any(char.isspace() for char in version):
        fail(f"runtime.md Version must not contain whitespace: {version!r}")
    backend = runtime_field(text, "Backend")
    if backend not in ("cxx", "rust"):
        fail(f"runtime.md Backend must be cxx or rust: {backend!r}")
    platform = runtime_field(text, "Platform")
    for marker in ("Android", "arm64-v8a", "API 26", "FFmpeg 8.1.3"):
        if marker not in platform:
            fail(f"runtime.md Platform must mention {marker!r}: {platform!r}")
    if "static" not in platform.lower():
        fail(f"runtime.md Platform must mention static FFmpeg: {platform!r}")
    if runtime_field(text, "ABI") != "arm64-v8a":
        fail("runtime.md ABI must be arm64-v8a")
    if runtime_field(text, "API") != "26":
        fail("runtime.md API must be 26")
    if runtime_field(text, "Linkage") != "static":
        fail("runtime.md Linkage must be static")
    if runtime_field(text, "FFmpeg-Version") != build_runtime.MOVIE_CODEC_VERSION:
        fail(
            "runtime.md FFmpeg-Version must be "
            + build_runtime.MOVIE_CODEC_VERSION
        )
    if runtime_field(text, "FFmpeg-Source-SHA256") != build_runtime.FFMPEG_SOURCE_SHA256:
        fail("runtime.md FFmpeg-Source-SHA256 does not match the pinned FFmpeg source")
    script_sha = runtime_field(text, "FFmpeg-Script-SHA256")
    if not re.fullmatch(r"[0-9a-f]{64}", script_sha):
        fail("runtime.md FFmpeg-Script-SHA256 must be 64 lowercase hex characters")
    script_path = ANDROID / "build_movie_codec.sh"
    if not script_path.is_file():
        fail("repository source file is missing: platform/android/build_movie_codec.sh")
    if script_sha != build_runtime.sha256_file(script_path):
        fail(
            "runtime.md FFmpeg-Script-SHA256 does not match "
            "platform/android/build_movie_codec.sh"
        )
    cache_key = runtime_field(text, "FFmpeg-Cache-Key")
    if not re.fullmatch(r"[0-9a-f]{64}", cache_key):
        fail("runtime.md FFmpeg-Cache-Key must be 64 lowercase hex characters")
    ndk_revision = runtime_field(text, "NDK-Pkg-Revision")
    if ndk_revision != build_runtime.NDK_VERIFIED_REVISION:
        fail(
            f"runtime.md NDK-Pkg-Revision must be {build_runtime.NDK_VERIFIED_REVISION}, "
            f"got {ndk_revision!r}"
        )
    if runtime_field(text, "Library-Filename") != "libsystemnnn.so":
        fail("runtime.md Library-Filename must be libsystemnnn.so")
    size_value = runtime_field(text, "Library-Size")
    if not re.fullmatch(r"[0-9]+", size_value):
        fail(f"runtime.md Library-Size must be decimal bytes: {size_value!r}")
    if int(size_value) != size:
        fail(
            f"runtime.md Library-Size {size_value} does not match "
            f"libsystemnnn.so size {size}"
        )
    sha_value = runtime_field(text, "Library-SHA256")
    if not re.fullmatch(r"[0-9a-f]{64}", sha_value):
        fail("runtime.md Library-SHA256 must be 64 lowercase hex characters")
    if sha_value != digest:
        fail(
            f"runtime.md Library-SHA256 does not match libsystemnnn.so "
            f"(actual {digest})"
        )
    if backend == "cxx":
        clang = runtime_field(text, "Toolchain-Clang")
        if not re.search(r"\bclang version \S+", clang):
            fail(f"runtime.md Toolchain-Clang has no Clang version: {clang!r}")
        linker = runtime_field(text, "Toolchain-Linker")
        if not re.search(r"\bLLD\s+\S+", linker):
            fail(f"runtime.md Toolchain-Linker has no Linker version: {linker!r}")
        cmake = runtime_field(text, "Toolchain-CMake")
        if not re.search(r"\d+(?:\.\d+)+", cmake):
            fail(f"runtime.md Toolchain-CMake has no CMake version: {cmake!r}")
    else:
        rustc_value = runtime_field(text, "Toolchain-Rustc")
        if "rustc" not in rustc_value or build_runtime.RUST_VERSION not in rustc_value:
            fail(
                f"runtime.md Toolchain-Rustc must record rustc {build_runtime.RUST_VERSION}: "
                f"{rustc_value!r}"
            )
        cargo_value = runtime_field(text, "Toolchain-CargoNdk")
        if (
            "cargo-ndk" not in cargo_value
            or build_runtime.CARGO_NDK_VERSION not in cargo_value
        ):
            fail(
                "runtime.md Toolchain-CargoNdk must record cargo-ndk "
                f"{build_runtime.CARGO_NDK_VERSION}: {cargo_value!r}"
            )
    test_body = runtime_section(text, "测试结果")
    if not any(
        line.startswith("- ") and line[2:].strip() for line in test_body.splitlines()
    ):
        fail("runtime.md 测试结果 section must contain at least one list item")
    rebuild_body = runtime_section(text, "复建命令")
    expected_command = (
        f"python3 platform/android/build_runtime.py --native {backend} --dist "
    )
    if expected_command not in rebuild_body:
        fail(f"runtime.md 复建命令 must contain '{expected_command}<dir>'")
    if build_runtime.FFMPEG_SOURCE not in rebuild_body:
        fail(f"runtime.md 复建命令 must mention {build_runtime.FFMPEG_SOURCE}")
    if build_runtime.FFMPEG_SOURCE_URL not in rebuild_body:
        fail("runtime.md 复建命令 must include the FFmpeg source codeload URL")
    if build_runtime.FFMPEG_SOURCE_SHA256 not in rebuild_body:
        fail("runtime.md 复建命令 must include the FFmpeg source SHA-256 check")
    if "curl " not in rebuild_body:
        fail("runtime.md 复建命令 must include the curl download command")
    licenses_body = runtime_section(text, "许可与源码固定链接")
    for label, url in source_links(commit):
        if url not in licenses_body:
            fail(f"runtime.md 许可与源码固定链接 is missing {label}: {url}")
    check_no_local_paths(text, dist=dist)
    return backend


def verify_dist_dir(dist, ndk):
    dist = Path(dist)
    check_dist_exact(dist)
    lib = dist / "libsystemnnn.so"
    try:
        sums_text = (dist / "SHA256SUMS").read_text(encoding="utf-8")
    except (OSError, UnicodeDecodeError) as exc:
        fail(f"cannot read SHA256SUMS: {exc}")
    validate_sha256sums(sums_text, lib)
    info = verify_library(lib, ndk)
    try:
        runtime_text = (dist / "runtime.md").read_text(encoding="utf-8")
    except (OSError, UnicodeDecodeError) as exc:
        fail(f"cannot read runtime.md: {exc}")
    backend = validate_runtime_md(
        runtime_text, info["size"], info["sha256"], dist=dist
    )
    return info, backend


def compute_ffmpeg_cache_key(backend, ndk, script_sha):
    components = (
        ("source_sha256", build_runtime.FFMPEG_SOURCE_SHA256),
        ("script_sha256", script_sha),
        ("ndk", build_runtime.ndk_identity(ndk)),
        ("abi", build_runtime.ABI),
        ("api", build_runtime.ANDROID_API),
        ("linkage", "static"),
        ("backend", backend),
    )
    payload = "".join(f"{name}={value}\n" for name, value in components)
    return hashlib.sha256(payload.encode("utf-8")).hexdigest()


def detect_cmake_version():
    try:
        cmake = build_runtime.resolve_cmake()
    except SystemExit as exc:
        fail(f"{exc}; pass --build-info to supply cmake_version")
    try:
        proc = subprocess.run(
            [str(cmake), "--version"],
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )
    except OSError as exc:
        fail(f"cannot run cmake: {exc}")
    match = re.search(r"cmake version\s+(\S+)", proc.stdout)
    if proc.returncode != 0 or not match:
        fail(f"cannot determine CMake version: {(proc.stderr or proc.stdout).strip()}")
    return match.group(1)


def detect_rust_versions():
    rustc = os.getenv("RUSTC") or shutil.which("rustc")
    if not rustc:
        fail(
            f"rustc not found on PATH; install Rust {build_runtime.RUST_VERSION} "
            "or pass --build-info"
        )
    try:
        proc = subprocess.run(
            [str(rustc), "--version"],
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )
    except OSError as exc:
        fail(f"cannot run rustc: {exc}")
    match = re.search(r"\brustc\s+(\S+)", proc.stdout)
    if proc.returncode != 0 or not match:
        fail(f"rustc --version failed: {(proc.stderr or proc.stdout).strip()}")
    rustc_version = match.group(1)
    cargo = os.getenv("CARGO") or shutil.which("cargo")
    if not cargo:
        fail(
            f"cargo not found on PATH; install cargo-ndk {build_runtime.CARGO_NDK_VERSION} "
            "or pass --build-info"
        )
    try:
        probe = subprocess.run(
            [str(cargo), "ndk", "--version"],
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )
    except OSError as exc:
        fail(f"cannot run cargo: {exc}")
    combined = probe.stdout + " " + probe.stderr
    match = re.search(r"\b(\d+(?:\.\d+)+)\b", combined)
    if probe.returncode != 0 or not match:
        fail(f"cargo ndk --version failed: {combined.strip()}")
    return rustc_version, match.group(1)


def check_release_sources():
    missing = [rel for rel in RELEASE_SOURCE_FILES if not (ROOT / rel).is_file()]
    if missing:
        fail(
            "cannot generate runtime.md; required repository source files are missing: "
            + ", ".join(missing)
        )


def load_build_info_file(path, required):
    path = Path(path)
    if not path.is_file():
        if required:
            fail(f"build info not found: {path}")
        return None
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError) as exc:
        fail(f"cannot read build info {path.name}: {exc}")
    if not isinstance(data, dict):
        fail(f"build info must be a JSON object: {path.name}")
    return data


def metadata_from_build_info(info, backend, ndk, script_sha, size, digest):
    if info.get("backend") != backend:
        fail(
            f"build-info backend {info.get('backend')!r} does not match "
            f"--backend {backend}"
        )
    if info.get("abi") != build_runtime.ABI:
        fail(f"build-info abi must be {build_runtime.ABI}")
    if str(info.get("api")) != build_runtime.ANDROID_API:
        fail(f"build-info api must be {build_runtime.ANDROID_API}")
    if info.get("linkage") != "static":
        fail("build-info linkage must be static")
    if info.get("ffmpeg_version") != build_runtime.MOVIE_CODEC_VERSION:
        fail(f"build-info ffmpeg_version must be {build_runtime.MOVIE_CODEC_VERSION}")
    if info.get("ffmpeg_source_sha256") != build_runtime.FFMPEG_SOURCE_SHA256:
        fail("build-info ffmpeg_source_sha256 does not match the pinned FFmpeg source")
    if info.get("ffmpeg_script_sha256") != script_sha:
        fail(
            "build-info ffmpeg_script_sha256 does not match "
            "platform/android/build_movie_codec.sh"
        )
    cache_key = info.get("ffmpeg_cache_key")
    if not isinstance(cache_key, str) or not re.fullmatch(r"[0-9a-f]{64}", cache_key):
        fail("build-info ffmpeg_cache_key must be 64 lowercase hex characters")
    actual_ndk_revision = build_runtime.ndk_revision(ndk)
    if info.get("ndk_revision") != actual_ndk_revision:
        fail(
            f"build-info ndk_revision {info.get('ndk_revision')!r} does not match "
            f"NDK Pkg.Revision {actual_ndk_revision}"
        )
    if actual_ndk_revision != build_runtime.NDK_VERIFIED_REVISION:
        fail(
            f"release requires NDK Pkg.Revision {build_runtime.NDK_VERIFIED_REVISION}, "
            f"found {actual_ndk_revision}"
        )
    source_commit = info.get("source_commit")
    if not isinstance(source_commit, str) or not re.fullmatch(
        r"[0-9a-f]{40}", source_commit
    ):
        fail("build-info source_commit must be a 40-character lowercase hex commit")
    player_version = info.get("player_version")
    if not isinstance(player_version, str) or not player_version.strip():
        fail("build-info player_version must be a non-empty string")
    artifact = info.get("artifact")
    if not isinstance(artifact, dict):
        fail("build-info artifact must be an object")
    if artifact.get("filename") != "libsystemnnn.so":
        fail("build-info artifact filename must be libsystemnnn.so")
    if artifact.get("size_bytes") != size:
        fail(
            f"build-info artifact size {artifact.get('size_bytes')!r} does not match "
            f"libsystemnnn.so size {size}"
        )
    if artifact.get("sha256") != digest:
        fail("build-info artifact sha256 does not match libsystemnnn.so")
    meta = {
        "ffmpeg_source_sha256": build_runtime.FFMPEG_SOURCE_SHA256,
        "ffmpeg_script_sha256": script_sha,
        "ffmpeg_cache_key": cache_key,
        "ndk_revision": actual_ndk_revision,
        "cmake": None,
        "rustc": None,
        "cargo_ndk": None,
    }
    if backend == "cxx":
        cmake = info.get("cmake_version")
        if not isinstance(cmake, str) or not re.search(r"\d+(?:\.\d+)+", cmake):
            fail("build-info cmake_version must be a version string")
        meta["cmake"] = cmake.strip()
    else:
        rustc_version = info.get("rustc_version")
        if rustc_version != build_runtime.RUST_VERSION:
            fail(
                f"build-info rustc_version must be {build_runtime.RUST_VERSION}, "
                f"got {rustc_version!r}"
            )
        cargo_ndk_version = info.get("cargo_ndk_version")
        if cargo_ndk_version != build_runtime.CARGO_NDK_VERSION:
            fail(
                f"build-info cargo_ndk_version must be {build_runtime.CARGO_NDK_VERSION}, "
                f"got {cargo_ndk_version!r}"
            )
        meta["rustc"] = rustc_version
        meta["cargo_ndk"] = cargo_ndk_version
    return meta, player_version.strip()


def metadata_from_toolchain(backend, ndk, script_sha):
    actual_ndk_revision = build_runtime.ndk_revision(ndk)
    if actual_ndk_revision != build_runtime.NDK_VERIFIED_REVISION:
        fail(
            f"release requires NDK Pkg.Revision {build_runtime.NDK_VERIFIED_REVISION}, "
            f"found {actual_ndk_revision}"
        )
    archive = ROOT / "build/tyranor" / build_runtime.FFMPEG_SOURCE
    if archive.is_file():
        archive_digest = build_runtime.sha256_file(archive)
        if archive_digest != build_runtime.FFMPEG_SOURCE_SHA256:
            fail(
                "cached FFmpeg source archive does not match the pinned SHA-256: "
                f"{archive_digest}"
            )
    cache_key = compute_ffmpeg_cache_key(backend, ndk, script_sha)
    meta = {
        "ffmpeg_source_sha256": build_runtime.FFMPEG_SOURCE_SHA256,
        "ffmpeg_script_sha256": script_sha,
        "ffmpeg_cache_key": cache_key,
        "ndk_revision": actual_ndk_revision,
        "cmake": None,
        "rustc": None,
        "cargo_ndk": None,
    }
    if backend == "cxx":
        meta["cmake"] = detect_cmake_version()
    else:
        rustc_version, cargo_ndk_version = detect_rust_versions()
        if rustc_version != build_runtime.RUST_VERSION:
            fail(
                f"rustc {build_runtime.RUST_VERSION} is required for release, "
                f"found {rustc_version}"
            )
        if cargo_ndk_version != build_runtime.CARGO_NDK_VERSION:
            fail(
                f"cargo-ndk {build_runtime.CARGO_NDK_VERSION} is required for release, "
                f"found {cargo_ndk_version}"
            )
        meta["rustc"] = rustc_version
        meta["cargo_ndk"] = cargo_ndk_version
    return meta


def resolve_commit(explicit):
    if explicit is not None:
        value = explicit.strip()
        if not re.fullmatch(r"[0-9a-f]{40}", value):
            fail(
                "--commit must be a 40-character lowercase hex commit, "
                f"got {explicit!r}"
            )
        return value
    env = os.getenv("GITHUB_SHA", "").strip()
    if env:
        if not re.fullmatch(r"[0-9a-f]{40}", env):
            fail(
                "GITHUB_SHA must be a 40-character lowercase hex commit, "
                f"got {env!r}"
            )
        return env
    try:
        proc = subprocess.run(
            ["git", "-C", str(ROOT), "rev-parse", "HEAD"],
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )
    except OSError as exc:
        fail(f"cannot run git to resolve the source commit: {exc}")
    value = proc.stdout.strip()
    if proc.returncode != 0 or not re.fullmatch(r"[0-9a-f]{40}", value):
        fail(
            "cannot resolve source commit; pass --commit, set GITHUB_SHA, "
            "or run in a git checkout"
        )
    return value


def manifest_version():
    manifest = ANDROID / "player" / "AndroidManifest.xml"
    try:
        text = manifest.read_text(encoding="utf-8")
    except OSError:
        return None
    match = re.search(r'android:versionName="([^"]+)"', text)
    return match.group(1).strip() if match else None


def resolve_player_version(explicit, build_info=None):
    if explicit is not None:
        version = explicit.strip()
        if not version or any(char.isspace() for char in version):
            fail(
                "--version must be a non-empty version without whitespace, "
                f"got {explicit!r}"
            )
        return version
    version = manifest_version()
    if version:
        return version
    if build_info and isinstance(build_info.get("player_version"), str):
        fallback = build_info["player_version"].strip()
        if fallback:
            return fallback
    fail("cannot determine player version from AndroidManifest.xml; pass --version")


def render_runtime_md(backend, meta, commit, version, info, test_results):
    size = info["size"]
    digest = info["sha256"]
    jni = info["jni"]
    needed = ", ".join(info["needed"])
    aligns = ", ".join(sorted(set(info["load_aligns"])))
    platform = (
        f"Android {build_runtime.ABI} (AArch64) / API {build_runtime.ANDROID_API} / "
        f"FFmpeg {build_runtime.MOVIE_CODEC_VERSION} (static)"
    )
    lines = [
        "# SystemNNN-Emberfall Native Runtime",
        "",
        "Android arm64-v8a 单库发行元数据。发行附件固定为 libsystemnnn.so、SHA256SUMS、runtime.md；"
        f"FFmpeg {build_runtime.MOVIE_CODEC_VERSION} 静态链接，不含独立 FFmpeg 共享库或 libc++_shared.so。",
        "",
        f"Source-Commit: {commit}",
        f"Version: {version}",
        f"Backend: {backend}",
        f"Platform: {platform}",
        f"ABI: {build_runtime.ABI}",
        f"API: {build_runtime.ANDROID_API}",
        "Linkage: static",
        f"FFmpeg-Version: {build_runtime.MOVIE_CODEC_VERSION}",
        f"FFmpeg-Source-SHA256: {meta['ffmpeg_source_sha256']}",
        f"FFmpeg-Script-SHA256: {meta['ffmpeg_script_sha256']}",
        f"FFmpeg-Cache-Key: {meta['ffmpeg_cache_key']}",
        f"NDK-Pkg-Revision: {meta['ndk_revision']}",
    ]
    if backend == "cxx":
        lines.extend(
            [
                f"Toolchain-Clang: {meta['clang']}",
                f"Toolchain-Linker: {meta['linker']}",
                f"Toolchain-CMake: {meta['cmake']}",
            ]
        )
    else:
        lines.extend(
            [
                f"Toolchain-Rustc: rustc {meta['rustc']}",
                f"Toolchain-CargoNdk: cargo-ndk {meta['cargo_ndk']}",
            ]
        )
    lines.extend(
        [
            "Library-Filename: libsystemnnn.so",
            f"Library-Size: {size}",
            f"Library-SHA256: {digest}",
            "",
            "## 库",
            "",
            f"- libsystemnnn.so：{size} 字节，SHA-256 {digest}。",
            f"- ELF：ELF64、小端、ET_DYN 共享库、AArch64；全部 PT_LOAD 对齐 {aligns}。",
            f"- 动态依赖（NEEDED）：{needed}。",
            f"- JNI 契约：{jni['required']}/{jni['required']} 个 emberfall_current 符号"
            f"（含 TYN {jni['tyn_required']}/{jni['tyn_required']} host 方法）；"
            f"Java 导出 {jni['java_exports']} 个，允许遗留 "
            f"{jni['legacy_present']}/{jni['legacy_allowed']}、smoke "
            f"{jni['smoke_present']}/{jni['smoke_allowed']}，其他 0 个。",
            "",
            "## 测试结果",
            "",
        ]
    )
    if test_results:
        for item in test_results:
            lines.append(f"- {item}")
    else:
        lines.append(
            "- 自动校验：python3 platform/android/verify_runtime.py --dist dist --verify-dist "
            "PASS（ELF64/AArch64、PT_LOAD 对齐、"
            f"{len(info['needed'])} 项系统 NEEDED、JNI 契约 "
            f"{jni['required']}/{jni['required']}）。"
        )
        lines.append("- 真机验收结果另行记录，本文件不声明设备测试结论。")
    toolchain_note = (
        "CMake 3.22+。"
        if backend == "cxx"
        else f"Rust {build_runtime.RUST_VERSION}、cargo-ndk {build_runtime.CARGO_NDK_VERSION}。"
    )
    lines.extend(
        [
            "",
            "## 复建命令",
            "",
            f"需要 Android NDK r28（Pkg.Revision {build_runtime.NDK_VERIFIED_REVISION}）与 "
            + toolchain_note,
            "FFmpeg 源码由 build_runtime.py 自动校验 SHA-256；也可先手动下载并核对：",
            "",
            "```sh",
            "mkdir -p build/tyranor",
            f"curl -fL --proto '=https' --proto-redir '=https' -o build/tyranor/"
            f"{build_runtime.FFMPEG_SOURCE} {build_runtime.FFMPEG_SOURCE_URL}",
            f"shasum -a 256 build/tyranor/{build_runtime.FFMPEG_SOURCE}  "
            f"# 期望 {build_runtime.FFMPEG_SOURCE_SHA256}（Linux 可用 sha256sum）",
            f"python3 platform/android/build_runtime.py --native {backend} --dist dist",
            "```",
            "",
            "构建产物写入 dist/libsystemnnn.so，随后可重新运行 "
            f"`python3 platform/android/verify_runtime.py --dist dist --write-release --backend {backend}` "
            "生成同目录的 SHA256SUMS 与 runtime.md。",
            "",
            "## 许可与源码固定链接",
            "",
            f"以下链接固定到完整源码提交 `{commit}` 与 FFmpeg "
            f"{build_runtime.MOVIE_CODEC_VERSION} 源码标签：",
            "",
            f"- 源码树：<{GITHUB_REPO}/tree/{commit}>",
            f"- 许可证：[LICENSE]({GITHUB_REPO}/blob/{commit}/LICENSE)",
            f"- 第三方声明：[THIRD_PARTY_NOTICES.md]({GITHUB_REPO}/blob/{commit}/THIRD_PARTY_NOTICES.md)",
            f"- FFmpeg {build_runtime.MOVIE_CODEC_VERSION} 源码：["
            f"{build_runtime.FFMPEG_SOURCE}（codeload）]({build_runtime.FFMPEG_SOURCE_URL})",
            f"- FFmpeg {build_runtime.MOVIE_CODEC_VERSION} 许可证："
            f"[COPYING.LGPLv2.1]"
            f"(https://github.com/FFmpeg/FFmpeg/blob/n{build_runtime.MOVIE_CODEC_VERSION}/COPYING.LGPLv2.1)",
            f"- FFmpeg 构建脚本：[platform/android/build_movie_codec.sh]"
            f"({GITHUB_REPO}/blob/{commit}/platform/android/build_movie_codec.sh)",
            f"- 静态重链接说明：[platform/android/tyn/README.md"
            f"「用修改过的 FFmpeg 重新链接单库」]"
            f"({GITHUB_REPO}/blob/{commit}/platform/android/tyn/README.md)",
            f"- zlib 许可：[core/third_party/zlib/LICENSE]"
            f"({GITHUB_REPO}/blob/{commit}/core/third_party/zlib/LICENSE)",
            f"- libpng 许可：[core/third_party/libpng/LICENSE]"
            f"({GITHUB_REPO}/blob/{commit}/core/third_party/libpng/LICENSE)",
            f"- stb_vorbis 源码及许可：[core/third_party/stb/stb_vorbis.c]"
            f"({GITHUB_REPO}/blob/{commit}/core/third_party/stb/stb_vorbis.c)",
            f"- stb_image 源码及许可：[core/third_party/stb/stb_image.h]"
            f"({GITHUB_REPO}/blob/{commit}/core/third_party/stb/stb_image.h)",
            f"- VNTranslationTools 许可：[platform/android/app/assets/licenses/"
            f"VNTranslationTools-MIT.txt]"
            f"({GITHUB_REPO}/blob/{commit}/platform/android/app/assets/licenses/"
            f"VNTranslationTools-MIT.txt)",
            f"- Rust 依赖许可：[platform/android/gen_rust_licenses.py]"
            f"({GITHUB_REPO}/blob/{commit}/platform/android/gen_rust_licenses.py) "
            "依据 Cargo.lock 与本地 cargo registry 源生成 rust-licenses.txt"
            "（写入 APK assets/licenses/）并更新 THIRD_PARTY_NOTICES.md。",
            "",
        ]
    )
    return "\n".join(lines)


def write_atomic(path, content):
    path = Path(path)
    pending = path.with_name("." + path.name + ".tmp")
    try:
        with open(pending, "w", encoding="utf-8", newline="\n") as handle:
            handle.write(content)
        os.replace(pending, path)
    except OSError as exc:
        try:
            if pending.exists():
                pending.unlink()
        except OSError:
            pass
        fail(f"cannot write {path.name}: {exc}")


def write_release(args, ndk):
    dist = Path(args.dist)
    check_write_release_entries(dist)
    lib = dist / "libsystemnnn.so"
    info = verify_library(lib, ndk)
    check_release_sources()
    script_sha = build_runtime.sha256_file(ANDROID / "build_movie_codec.sh")
    build_info = None
    if args.build_info is not None:
        build_info = load_build_info_file(
            Path(args.build_info).expanduser(), required=True
        )
    else:
        default_info = (
            ROOT
            / "build"
            / "native-runtime"
            / f"{args.backend}-arm64-static"
            / "build-info.json"
        )
        build_info = load_build_info_file(default_info, required=False)
    if build_info is not None:
        meta, _ = metadata_from_build_info(
            build_info,
            args.backend,
            ndk,
            script_sha,
            info["size"],
            info["sha256"],
        )
    else:
        meta = metadata_from_toolchain(args.backend, ndk, script_sha)
    clang, linker, _ = parse_comment_toolchain(info["comment"])
    if args.backend == "cxx":
        if not clang or not linker:
            fail(
                "libsystemnnn.so ELF .comment is missing Clang/Linker versions "
                "required for cxx release metadata"
            )
        meta["clang"] = clang
        meta["linker"] = linker
    commit = resolve_commit(args.commit)
    version = resolve_player_version(args.player_version, build_info)
    test_results = []
    for raw in args.test_result or []:
        text = raw.strip()
        if not text:
            fail("--test-result must not be empty")
        if "\n" in text or "\r" in text:
            fail("--test-result must be a single line")
        test_results.append(text)
    runtime_text = render_runtime_md(
        args.backend, meta, commit, version, info, test_results
    )
    validate_runtime_md(runtime_text, info["size"], info["sha256"], dist=dist)
    sums_text = f"{info['sha256']}  libsystemnnn.so\n"
    write_atomic(dist / "SHA256SUMS", sums_text)
    write_atomic(dist / "runtime.md", runtime_text)
    final_info, final_backend = verify_dist_dir(dist, ndk)
    print_library_summary(final_info, "libsystemnnn.so")
    print(f"PASS dist whitelist: {', '.join(DIST_FILES)}")
    print(
        f"PASS runtime.md: commit {commit}, backend {final_backend}, "
        f"version {version}, fixed source links ok, no local paths"
    )
    print("wrote release materials: SHA256SUMS, runtime.md")
    return 0


def main(argv=None):
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument(
        "--library",
        type=Path,
        metavar="PATH",
        help="verify a single libsystemnnn.so",
    )
    mode.add_argument(
        "--verify-dist",
        action="store_true",
        help="verify a release dist directory (exactly libsystemnnn.so, SHA256SUMS, runtime.md)",
    )
    mode.add_argument(
        "--write-release",
        action="store_true",
        help="verify dist/libsystemnnn.so and write SHA256SUMS and runtime.md",
    )
    parser.add_argument(
        "--dist", type=Path, help="release dist directory (required with --verify-dist/--write-release)"
    )
    parser.add_argument(
        "--ndk",
        type=Path,
        help="Android NDK root (default: SYSTEMNNN_NDK or Android SDK auto-detection)",
    )
    parser.add_argument(
        "--backend",
        choices=("cxx", "rust"),
        help="native backend (required with --write-release)",
    )
    parser.add_argument(
        "--build-info",
        type=Path,
        help="build-info.json produced by build_runtime.py",
    )
    parser.add_argument(
        "--test-result",
        action="append",
        default=[],
        metavar="TEXT",
        help="test result recorded in runtime.md; repeatable",
    )
    parser.add_argument(
        "--commit", help="40-character lowercase hex source commit"
    )
    parser.add_argument(
        "--version",
        dest="player_version",
        help="player version metadata (default: AndroidManifest.xml versionName)",
    )
    args = parser.parse_args(argv)
    try:
        if args.library is not None:
            extra = []
            if args.dist is not None:
                extra.append("--dist")
            if args.backend is not None:
                extra.append("--backend")
            if args.build_info is not None:
                extra.append("--build-info")
            if args.test_result:
                extra.append("--test-result")
            if args.commit is not None:
                extra.append("--commit")
            if args.player_version is not None:
                extra.append("--version")
            if extra:
                parser.error("--library cannot be combined with " + ", ".join(extra))
            ndk = resolve_ndk_dir(args.ndk)
            info = verify_library(args.library, ndk)
            print_library_summary(info, str(args.library))
            print("native runtime library checks passed")
            return 0
        if args.dist is None:
            parser.error("--dist is required with --verify-dist/--write-release")
        if args.verify_dist:
            extra = []
            if args.backend is not None:
                extra.append("--backend")
            if args.build_info is not None:
                extra.append("--build-info")
            if args.test_result:
                extra.append("--test-result")
            if args.commit is not None:
                extra.append("--commit")
            if args.player_version is not None:
                extra.append("--version")
            if extra:
                parser.error("--verify-dist cannot be combined with " + ", ".join(extra))
            ndk = resolve_ndk_dir(args.ndk)
            info, backend = verify_dist_dir(args.dist, ndk)
            print_library_summary(info, "libsystemnnn.so")
            print(f"PASS dist whitelist: {', '.join(DIST_FILES)}")
            print(
                f"PASS runtime.md: backend {backend}, fixed source links ok, no local paths"
            )
            print("native runtime dist checks passed")
            return 0
        if args.backend is None:
            parser.error("--backend is required with --write-release")
        ndk = resolve_ndk_dir(args.ndk)
        return write_release(args, ndk)
    except VerifyError as exc:
        print(f"FAIL: {exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
