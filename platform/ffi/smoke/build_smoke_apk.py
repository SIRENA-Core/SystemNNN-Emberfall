#!/usr/bin/env python3
"""Build the Phase 0 smoke APK entirely from local Android SDK tools.

This packages `com.emberfall.smoke.Smoke` together with the Rust cdylib
`libsystemnnn.so` produced by `cargo ndk -t arm64-v8a -p 26 build`.
It never installs or touches a device.

Output (idempotently overwritten):
  build/smoke/emberfall-smoke.apk
"""

from __future__ import annotations

import argparse
import os
import shutil
import subprocess
import sys
import zipfile
from pathlib import Path

SMOKE_DIR = Path(__file__).resolve().parent
ROOT = SMOKE_DIR.parents[2]
JAVA_SOURCE = SMOKE_DIR / "java" / "com" / "emberfall" / "smoke" / "Smoke.java"
MANIFEST = SMOKE_DIR / "AndroidManifest.xml"
DEFAULT_LIB = ROOT / "target" / "aarch64-linux-android" / "debug" / "libsystemnnn.so"
OUT_DIR = ROOT / "build" / "smoke"
FINAL_APK = OUT_DIR / "emberfall-smoke.apk"

BUILD_TOOLS_FALLBACK = "36.0.0"
KEYSTORE_PASSWORD = "emberfall-smoke"
KEY_ALIAS = "emberfall-smoke"
MIN_SDK = 26


def version_key(name: str) -> tuple[int, ...]:
    parts = []
    for part in name.replace("android-", "").split("."):
        digits = "".join(ch for ch in part if ch.isdigit())
        parts.append(int(digits) if digits else 0)
    return tuple(parts)


def find_sdk() -> Path:
    for var in ("ANDROID_SDK_ROOT", "ANDROID_HOME"):
        value = os.environ.get(var)
        if value and Path(value).is_dir():
            return Path(value)
    default = Path.home() / "Library" / "Android" / "sdk"
    if default.is_dir():
        return default
    raise SystemExit("Android SDK not found; set ANDROID_SDK_ROOT or ANDROID_HOME")


def find_build_tools(sdk: Path) -> Path:
    root = sdk / "build-tools"
    preferred = root / BUILD_TOOLS_FALLBACK
    if preferred.is_dir():
        return preferred
    candidates = sorted(
        (path for path in root.iterdir() if path.is_dir()),
        key=lambda path: version_key(path.name),
    )
    if not candidates:
        raise SystemExit(f"no build-tools installed under {root}")
    return candidates[-1]


def find_android_jar(sdk: Path) -> Path:
    platforms = sdk / "platforms"
    preferred = platforms / "android-35" / "android.jar"
    if preferred.is_file():
        return preferred
    candidates = sorted(
        platforms.glob("android-*/android.jar"),
        key=lambda path: version_key(path.parent.name),
        reverse=True,
    )
    if not candidates:
        raise SystemExit(f"no android.jar found under {platforms}")
    return candidates[0]


def find_java_tool(name: str) -> Path:
    java_home = os.environ.get("JAVA_HOME")
    if java_home:
        candidate = Path(java_home) / "bin" / name
        if candidate.is_file():
            return candidate
    found = shutil.which(name)
    if found:
        return Path(found)
    raise SystemExit(f"{name} not found (set JAVA_HOME or add it to PATH)")


def run(cmd: list[Path | str], *, env: dict[str, str], capture: bool = False) -> subprocess.CompletedProcess[str]:
    printable = " ".join(str(part) for part in cmd)
    print(f"+ {printable}", flush=True)
    result = subprocess.run(
        [str(part) for part in cmd],
        env=env,
        text=True,
        capture_output=capture,
    )
    if result.returncode != 0:
        if capture:
            if result.stdout:
                sys.stderr.write(result.stdout)
            if result.stderr:
                sys.stderr.write(result.stderr)
        raise SystemExit(f"command failed ({result.returncode}): {printable}")
    return result


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--lib", type=Path, default=DEFAULT_LIB, help="path to libsystemnnn.so")
    args = parser.parse_args()

    lib_so = args.lib.resolve()
    if not lib_so.is_file():
        raise SystemExit(
            f"missing {lib_so}; build it first with:\n"
            "  cargo ndk -t arm64-v8a -p 26 build -p emberfall-android"
        )
    if not JAVA_SOURCE.is_file() or not MANIFEST.is_file():
        raise SystemExit(f"missing smoke sources under {SMOKE_DIR}")

    sdk = find_sdk()
    build_tools = find_build_tools(sdk)
    android_jar = find_android_jar(sdk)
    aapt2 = build_tools / "aapt2"
    zipalign = build_tools / "zipalign"
    apksigner = build_tools / "apksigner"
    d8_jar = build_tools / "lib" / "d8.jar"
    for tool in (aapt2, zipalign, apksigner, d8_jar):
        if not tool.is_file():
            raise SystemExit(f"missing build-tool component: {tool}")

    javac = find_java_tool("javac")
    java = find_java_tool("java")
    keytool = find_java_tool("keytool")

    env = os.environ.copy()
    env["PATH"] = str(java.parent) + os.pathsep + env.get("PATH", "")

    # Fresh, deterministic intermediate/output directory (idempotent rebuilds).
    shutil.rmtree(OUT_DIR, ignore_errors=True)
    classes_dir = OUT_DIR / "classes"
    dex_dir = OUT_DIR / "dex"
    for directory in (classes_dir, dex_dir):
        directory.mkdir(parents=True, exist_ok=True)

    print(f"SDK: {sdk}")
    print(f"build-tools: {build_tools}")
    print(f"android.jar: {android_jar}")
    print(f"native lib: {lib_so}")

    # 1. Compile the Java smoke activity against android.jar (Java 8 bytecode;
    #    D8 desugars it for minSdk 26).
    run(
        [
            javac,
            "-encoding",
            "UTF-8",
            "-source",
            "8",
            "-target",
            "8",
            "-Xlint:-options",
            "-cp",
            android_jar,
            "-d",
            classes_dir,
            JAVA_SOURCE,
        ],
        env=env,
    )

    # 2. Convert classes to DEX with D8.
    class_files = sorted(classes_dir.rglob("*.class"))
    if not class_files:
        raise SystemExit("javac produced no .class files")
    run(
        [
            java,
            "-cp",
            d8_jar,
            "com.android.tools.r8.D8",
            "--lib",
            android_jar,
            "--min-api",
            str(MIN_SDK),
            "--output",
            dex_dir,
            *class_files,
        ],
        env=env,
    )
    classes_dex = dex_dir / "classes.dex"
    if not classes_dex.is_file():
        raise SystemExit("D8 produced no classes.dex")

    # 3. Link the manifest into a base APK with aapt2.
    base_apk = OUT_DIR / "base.apk"
    run(
        [
            aapt2,
            "link",
            "-o",
            base_apk,
            "-I",
            android_jar,
            "--manifest",
            MANIFEST,
        ],
        env=env,
    )

    # 4. Add classes.dex and the native library (stored uncompressed so the
    #    .so can be 16 KiB page-aligned inside the APK).
    unsigned_apk = OUT_DIR / "unsigned.apk"
    shutil.copyfile(base_apk, unsigned_apk)
    with zipfile.ZipFile(unsigned_apk, "a", compression=zipfile.ZIP_STORED) as archive:
        archive.write(classes_dex, "classes.dex")
        archive.write(lib_so, f"lib/arm64-v8a/{lib_so.name}")

    # 5. Align: -P 16 enforces 16 KiB alignment for uncompressed .so entries.
    aligned_apk = OUT_DIR / "aligned.apk"
    run(
        [zipalign, "-f", "-P", "16", "4", unsigned_apk, aligned_apk],
        env=env,
    )

    # 6. Local throwaway PKCS12 debug keystore (test package only).
    keystore = OUT_DIR / "debug-smoke.p12"
    run(
        [
            keytool,
            "-genkeypair",
            "-keystore",
            keystore,
            "-storetype",
            "PKCS12",
            "-storepass",
            KEYSTORE_PASSWORD,
            "-keypass",
            KEYSTORE_PASSWORD,
            "-alias",
            KEY_ALIAS,
            "-keyalg",
            "RSA",
            "-keysize",
            "2048",
            "-validity",
            "10000",
            "-dname",
            "CN=Emberfall Smoke,O=Emberfall,C=US",
            "-noprompt",
        ],
        env=env,
        capture=True,
    )
    os.chmod(keystore, 0o600)

    # 7. Sign (v2/v3 by default) and write the final APK.
    run(
        [
            apksigner,
            "sign",
            "--ks",
            keystore,
            "--ks-type",
            "PKCS12",
            "--ks-key-alias",
            KEY_ALIAS,
            "--ks-pass",
            f"pass:{KEYSTORE_PASSWORD}",
            "--key-pass",
            f"pass:{KEYSTORE_PASSWORD}",
            "--out",
            FINAL_APK,
            aligned_apk,
        ],
        env=env,
    )

    # 8. Verify signature and alignment before reporting success.
    verify = run(
        [apksigner, "verify", "--verbose", "--print-certs", FINAL_APK],
        env=env,
        capture=True,
    )
    print(verify.stdout.strip())
    if verify.stderr.strip():
        print(verify.stderr.strip())

    run(
        [zipalign, "-c", "-P", "16", "-v", "4", FINAL_APK],
        env=env,
        capture=True,
    )
    print("zipalign -c -P 16 -v 4: OK")

    size = FINAL_APK.stat().st_size
    print(f"APK: {FINAL_APK} ({size} bytes, {size / 1024:.1f} KiB)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
