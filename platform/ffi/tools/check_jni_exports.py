#!/usr/bin/env python3
"""Verify the JNI export contract of the Rust-produced libsystemnnn.so.

Checks that every `static native` method declared in NativeGame.java,
NativeUiPreview.java and MoviePlayback.java has a matching
`Java_com_tyranor_runtime_systemnnn_*` dynamic symbol, that no other
`Java_com_tyranor_*` symbol is exported, and that the only extra exported
`Java_*` symbols are the two Phase 0 smoke shims
(`Java_com_emberfall_smoke_Smoke_nativeAbiVersion` and
`Java_com_emberfall_smoke_Smoke_nativeRuntimeProbe`).

Usage:
    python3 platform/ffi/tools/check_jni_exports.py
    python3 platform/ffi/tools/check_jni_exports.py --lib target/.../libsystemnnn.so
"""
from __future__ import annotations

import argparse
import os
import re
import shutil
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from gen_jni_trampolines import (  # noqa: E402
    CLASSES,
    EXPECTED_COUNTS,
    ROOT,
    parse_declarations,
)

DEFAULT_LIB = ROOT / "target/aarch64-linux-android/release/libsystemnnn.so"
SMOKE_SYMBOLS = frozenset(
    {
        "Java_com_emberfall_smoke_Smoke_nativeAbiVersion",
        "Java_com_emberfall_smoke_Smoke_nativeRuntimeProbe",
    }
)
TYRANOR_PREFIX = "Java_com_tyranor_"


def version_numbers(name: str) -> tuple[int, ...]:
    return tuple(int(part) for part in re.findall(r"\d+", name))


def find_llvm_nm(explicit: str | None) -> Path:
    if explicit:
        path = Path(explicit)
        if not path.is_file():
            raise SystemExit(f"error: --nm does not exist: {path}")
        return path

    ndk_roots: list[Path] = []
    for var in (
        "SYSTEMNNN_NDK",
        "ANDROID_NDK_HOME",
        "ANDROID_NDK_ROOT",
        "ANDROID_NDK",
        "NDK_HOME",
    ):
        value = os.environ.get(var)
        if value:
            ndk_roots.append(Path(value).expanduser())

    sdk_roots: list[Path] = []
    for var in ("ANDROID_SDK_ROOT", "ANDROID_HOME"):
        value = os.environ.get(var)
        if value:
            sdk_roots.append(Path(value).expanduser())
    sdk_roots.extend(
        [
            Path.home() / "Library/Android/sdk",
            Path.home() / "Android/Sdk",
            Path.home() / "Android/sdk",
        ]
    )
    for sdk in sdk_roots:
        ndk_dir = sdk / "ndk"
        if not ndk_dir.is_dir():
            continue
        entries = [
            entry
            for entry in ndk_dir.iterdir()
            if entry.is_dir() and version_numbers(entry.name)
        ]
        entries.sort(key=lambda entry: version_numbers(entry.name), reverse=True)
        ndk_roots.extend(entries)

    host_tags = (
        ("darwin-x86_64", "linux-x86_64")
        if sys.platform == "darwin"
        else ("linux-x86_64", "darwin-x86_64")
    )
    for ndk in ndk_roots:
        for tag in host_tags:
            candidate = ndk / "toolchains/llvm/prebuilt" / tag / "bin/llvm-nm"
            if candidate.is_file():
                return candidate

    found = shutil.which("llvm-nm")
    if found:
        return Path(found)
    raise SystemExit(
        "error: llvm-nm not found; pass --nm <path> or set ANDROID_NDK_HOME/SYSTEMNNN_NDK"
    )


def exported_symbols(lib: Path, nm: Path) -> list[str]:
    result = subprocess.run(
        [str(nm), "-D", "--defined-only", str(lib)],
        capture_output=True,
        text=True,
        check=False,
    )
    if result.returncode != 0:
        raise SystemExit(
            f"error: {nm} failed on {lib}:\n{result.stderr.strip()}"
        )
    symbols: list[str] = []
    for line in result.stdout.splitlines():
        parts = line.split()
        if not parts:
            continue
        name = parts[-1]
        if name.startswith("Java_"):
            symbols.append(name)
    return symbols


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument(
        "--lib",
        type=Path,
        default=DEFAULT_LIB,
        help=f"libsystemnnn.so to inspect (default: {DEFAULT_LIB.relative_to(ROOT)})",
    )
    parser.add_argument("--nm", help="path to NDK llvm-nm")
    args = parser.parse_args()

    lib = args.lib.resolve()
    if not lib.is_file():
        raise SystemExit(
            f"error: {lib} not found; build it with "
            "`cargo ndk -t arm64-v8a -P 26 build --locked --release -p emberfall-android`"
        )
    nm = find_llvm_nm(args.nm)

    methods = parse_declarations()
    expected = {method.symbol for method in methods}
    per_class = {
        java_class: sum(1 for m in methods if m.java_class == java_class)
        for java_class in CLASSES
    }

    exported = exported_symbols(lib, nm)
    seen: set[str] = set()
    duplicates: set[str] = set()
    for symbol in exported:
        if symbol in seen:
            duplicates.add(symbol)
        seen.add(symbol)

    tyranor = {symbol for symbol in seen if symbol.startswith(TYRANOR_PREFIX)}
    smoke = {symbol for symbol in seen if symbol.startswith("Java_com_emberfall_smoke_Smoke_")}
    allowed = expected | SMOKE_SYMBOLS
    missing = sorted(expected - seen)
    extra_tyranor = sorted(tyranor - expected)
    unexpected = sorted(seen - allowed)

    print(
        "Java declarations: "
        + ", ".join(f"{name}={per_class[name]}" for name in CLASSES)
        + f", total={len(expected)}"
    )
    print(
        f"exported Java_ symbols: total={len(seen)}, "
        f"tyranor={len(tyranor)}, smoke={len(smoke)}, other={len(unexpected)}"
    )
    if duplicates:
        print(f"duplicate exported Java_ symbols: {', '.join(sorted(duplicates))}")

    failed = False
    if missing:
        failed = True
        print(f"FAIL: missing declared JNI symbols ({len(missing)}):")
        for symbol in missing:
            print(f"  {symbol}")
    if extra_tyranor:
        failed = True
        print(f"FAIL: extra Java_com_tyranor_* symbols ({len(extra_tyranor)}):")
        for symbol in extra_tyranor:
            print(f"  {symbol}")
    if smoke != SMOKE_SYMBOLS:
        failed = True
        print(
            "FAIL: expected exactly the two smoke shims "
            f"{sorted(SMOKE_SYMBOLS)}, found {sorted(smoke)}"
        )
    if unexpected:
        failed = True
        print(f"FAIL: unexpected Java_* symbols ({len(unexpected)}):")
        for symbol in unexpected:
            print(f"  {symbol}")
    if duplicates:
        failed = True
    expected_total = sum(EXPECTED_COUNTS.values())
    if len(expected) != expected_total:
        failed = True
        print(f"FAIL: expected {expected_total} Java-declared methods, parsed {len(expected)}")

    if failed:
        return 1
    print(
        f"OK: all {len(expected)} Java-declared JNI symbols exported "
        f"({per_class['NativeGame']}+{per_class['NativeUiPreview']}+{per_class['MoviePlayback']}), "
        f"plus {len(SMOKE_SYMBOLS)} smoke shims; no extras"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
