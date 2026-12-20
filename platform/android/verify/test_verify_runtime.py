#!/usr/bin/env python3
"""Lightweight self-tests for platform/android/verify_runtime.py.

Run with:
    python3 platform/android/verify/test_verify_runtime.py -v

The tests start from dist/libsystemnnn.so and the NDK LLVM tools, build small
temporary fixtures (including tiny NDK clang shared objects with forbidden
DT_NEEDED entries), and assert that every rejected case exits non-zero.
"""
import hashlib
import json
import os
import shutil
import struct
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

VERIFY_DIR = Path(__file__).resolve().parent
ANDROID = VERIFY_DIR.parent
ROOT = ANDROID.parents[1]
if str(ANDROID) not in sys.path:
    sys.path.insert(0, str(ANDROID))
import build_runtime  # noqa: E402
import verify_runtime  # noqa: E402

VERIFY = ANDROID / "verify_runtime.py"
DIST_LIB = ROOT / "dist" / "libsystemnnn.so"
REQUIRED_SYMBOL = b"Java_com_tyranor_runtime_systemnnn_MoviePlayback_close"


def run_verify(*args, env=None):
    return subprocess.run(
        [sys.executable, str(VERIFY), *[str(arg) for arg in args]],
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        env=env,
    )


class VerifyRuntimeTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        if not DIST_LIB.is_file():
            raise unittest.SkipTest(f"release candidate not found: {DIST_LIB}")
        cls.ndk = verify_runtime.resolve_ndk_dir(None)
        cls.toolchain = build_runtime.ndk_llvm_bin(cls.ndk)
        cls.lib_bytes = DIST_LIB.read_bytes()
        cls.tmp_root = tempfile.TemporaryDirectory(prefix="verify-runtime-test-")
        cls.base = Path(cls.tmp_root.name)
        base_dist = cls.base / "base-dist"
        base_dist.mkdir()
        shutil.copyfile(DIST_LIB, base_dist / "libsystemnnn.so")
        result = run_verify(
            "--dist",
            base_dist,
            "--write-release",
            "--backend",
            "cxx",
            "--ndk",
            cls.ndk,
        )
        if result.returncode != 0:
            raise RuntimeError(
                "cannot create base dist fixture:\n" + result.stdout + result.stderr
            )
        cls.base_dist = base_dist

    @classmethod
    def tearDownClass(cls):
        cls.tmp_root.cleanup()

    def write_library(self, data, name="libsystemnnn.so"):
        case_dir = Path(tempfile.mkdtemp(dir=self.base))
        path = case_dir / name
        path.write_bytes(data)
        return path

    def copy_dist(self):
        target = Path(tempfile.mkdtemp(dir=self.base)) / "dist"
        shutil.copytree(self.base_dist, target)
        return target

    def test_positive_library_autodetect_ndk(self):
        result = run_verify("--library", DIST_LIB)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("192/192 required", result.stdout)
        self.assertIn("186/186 TYN host", result.stdout)
        self.assertIn("PASS ELF: ELF64", result.stdout)

    def test_positive_dist_verify(self):
        result = run_verify(
            "--dist", self.base_dist, "--verify-dist", "--ndk", self.ndk
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("PASS dist whitelist", result.stdout)
        self.assertIn("PASS runtime.md", result.stdout)

    def test_wrong_abi_machine(self):
        data = bytearray(self.lib_bytes)
        struct.pack_into("<H", data, 18, 62)  # EM_X86_64
        result = run_verify(
            "--library", self.write_library(data), "--ndk", self.ndk
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("AArch64", result.stderr)

    def test_truncated_corrupt_library(self):
        result = run_verify(
            "--library",
            self.write_library(self.lib_bytes[:4096]),
            "--ndk",
            self.ndk,
        )
        self.assertNotEqual(result.returncode, 0)
        result = run_verify(
            "--library", self.write_library(self.lib_bytes[:100]), "--ndk", self.ndk
        )
        self.assertNotEqual(result.returncode, 0)

    def test_missing_required_jni_symbol(self):
        self.assertIn(REQUIRED_SYMBOL, self.lib_bytes)
        replacement = b"X" + REQUIRED_SYMBOL[1:]
        self.assertEqual(len(replacement), len(REQUIRED_SYMBOL))
        data = self.lib_bytes.replace(REQUIRED_SYMBOL, replacement)
        result = run_verify(
            "--library", self.write_library(data), "--ndk", self.ndk
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("missing required JNI symbols", result.stderr)
        self.assertIn("MoviePlayback_close", result.stderr)

    def compile_needed_library(self, needed_name, link_name):
        directory = Path(tempfile.mkdtemp(dir=self.base))
        clang = self.toolchain / "aarch64-linux-android26-clang"
        self.assertTrue(clang.is_file(), f"missing NDK clang: {clang}")
        stub_c = directory / "stub.c"
        stub_c.write_text("int verify_stub(void) { return 1; }\n", encoding="utf-8")
        subprocess.run(
            [
                str(clang),
                "-shared",
                "-fPIC",
                "-Wl,-z,max-page-size=16384",
                f"-Wl,-soname,{needed_name}",
                str(stub_c),
                "-o",
                str(directory / needed_name),
            ],
            check=True,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )
        caller_c = directory / "caller.c"
        caller_c.write_text(
            "extern int verify_stub(void); "
            "int verify_call(void) { return verify_stub(); }\n",
            encoding="utf-8",
        )
        output = directory / "libfixture.so"
        subprocess.run(
            [
                str(clang),
                "-shared",
                "-fPIC",
                "-Wl,-z,max-page-size=16384",
                "-Wl,--no-as-needed",
                f"-L{directory}",
                f"-l{link_name}",
                str(caller_c),
                "-o",
                str(output),
            ],
            check=True,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )
        return output

    def test_forbidden_dynamic_dependencies(self):
        cases = (
            ("libavcodec.so", "avcodec", "forbidden dynamic FFmpeg"),
            ("libc++_shared.so", "c++_shared", "libc++_shared.so"),
            ("libSDL2.so", "SDL2", "forbidden SDL"),
            ("libundeclared.so", "undeclared", "undeclared dynamic dependencies"),
        )
        for needed_name, link_name, marker in cases:
            with self.subTest(needed=needed_name):
                fixture = self.compile_needed_library(needed_name, link_name)
                result = run_verify("--library", fixture, "--ndk", self.ndk)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(marker, result.stderr)

    def test_undeclared_java_symbol_rejected(self):
        legacy = b"Java_com_tyranor_runtime_systemnnn_NativeGame_copyStoryFrame"
        self.assertIn(legacy, self.lib_bytes)
        bogus = b"Java_com_tyranor_runtime_systemnnn_NativeGame_copyStoryFramX"
        self.assertEqual(len(legacy), len(bogus))
        data = self.lib_bytes.replace(legacy, bogus)
        result = run_verify(
            "--library", self.write_library(data), "--ndk", self.ndk
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("undeclared Java_com_tyranor", result.stderr)

    def test_tampered_sha256sums(self):
        dist = self.copy_dist()
        sums = dist / "SHA256SUMS"
        original = sums.read_text(encoding="utf-8")
        self.assertRegex(original, r"^[0-9a-f]{64}  libsystemnnn\.so\n$")
        flipped = ("0" if original[0] != "0" else "1") + original[1:]
        sums.write_text(flipped, encoding="utf-8")
        result = run_verify("--dist", dist, "--verify-dist", "--ndk", self.ndk)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("SHA256SUMS", result.stderr)
        sums.write_text("not-a-checksum\n", encoding="utf-8")
        result = run_verify("--dist", dist, "--verify-dist", "--ndk", self.ndk)
        self.assertNotEqual(result.returncode, 0)

    def test_extra_file_in_dist(self):
        dist = self.copy_dist()
        (dist / "extra.txt").write_text("unexpected\n", encoding="utf-8")
        result = run_verify("--dist", dist, "--verify-dist", "--ndk", self.ndk)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("unexpected", result.stderr)
        result = run_verify(
            "--dist",
            dist,
            "--write-release",
            "--backend",
            "cxx",
            "--ndk",
            self.ndk,
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("unexpected", result.stderr)

    def test_symlink_entry_in_dist(self):
        dist = self.copy_dist()
        sums = dist / "SHA256SUMS"
        real = dist.parent / "real-SHA256SUMS"
        shutil.move(str(sums), str(real))
        os.symlink(real, sums)
        result = run_verify("--dist", dist, "--verify-dist", "--ndk", self.ndk)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("symlink", result.stderr)

    def test_runtime_md_rejects_local_path(self):
        dist = self.copy_dist()
        runtime = dist / "runtime.md"
        text = runtime.read_text(encoding="utf-8")
        runtime.write_text(
            text + "\n- leaked /Users/example/private/path\n", encoding="utf-8"
        )
        result = run_verify("--dist", dist, "--verify-dist", "--ndk", self.ndk)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("local absolute path", result.stderr)

    def test_write_release_with_build_info(self):
        dist = self.copy_dist()
        for name in ("SHA256SUMS", "runtime.md"):
            (dist / name).unlink()
        commit = "c47315042faf18f579568b87c39d9d6b0ae7a2a9"
        cache_key = "a" * 64
        info = {
            "schema": 1,
            "backend": "cxx",
            "abi": "arm64-v8a",
            "api": "26",
            "linkage": "static",
            "ffmpeg_version": "8.1.3",
            "ffmpeg_source_sha256": build_runtime.FFMPEG_SOURCE_SHA256,
            "ffmpeg_script_sha256": build_runtime.sha256_file(
                ANDROID / "build_movie_codec.sh"
            ),
            "ffmpeg_cache_key": cache_key,
            "ndk_revision": build_runtime.ndk_revision(self.ndk),
            "source_commit": commit,
            "player_version": "0.9.1",
            "cmake_version": "9.9.9",
            "artifact": {
                "filename": "libsystemnnn.so",
                "size_bytes": len(self.lib_bytes),
                "sha256": hashlib.sha256(self.lib_bytes).hexdigest(),
            },
        }
        info_path = dist.parent / "build-info.json"
        info_path.write_text(json.dumps(info, indent=2), encoding="utf-8")
        result = run_verify(
            "--dist",
            dist,
            "--write-release",
            "--backend",
            "cxx",
            "--build-info",
            info_path,
            "--commit",
            commit,
            "--test-result",
            "fixture result one",
            "--test-result",
            "fixture result two",
            "--ndk",
            self.ndk,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        runtime_text = (dist / "runtime.md").read_text(encoding="utf-8")
        self.assertIn("Toolchain-CMake: 9.9.9", runtime_text)
        self.assertIn("FFmpeg-Cache-Key: " + cache_key, runtime_text)
        self.assertIn(f"Source-Commit: {commit}", runtime_text)
        self.assertIn("- fixture result one", runtime_text)
        self.assertIn("- fixture result two", runtime_text)
        verify = run_verify("--dist", dist, "--verify-dist", "--ndk", self.ndk)
        self.assertEqual(verify.returncode, 0, verify.stderr)

    def test_build_runtime_build_info_roundtrip(self):
        work = Path(tempfile.mkdtemp(dir=self.base)) / "runtime-work"
        work.mkdir()
        final = work / "libsystemnnn.so"
        shutil.copyfile(DIST_LIB, final)
        unstripped = work / "unstripped.so"
        unstripped.write_bytes(b"unstripped fixture")
        cache_key = "b" * 64
        build_dir = work / "build"
        build_dir.mkdir()
        info_path = build_runtime.write_build_info(
            "cxx", self.ndk, work / cache_key, final, unstripped, build_dir
        )
        info = json.loads(info_path.read_text(encoding="utf-8"))
        self.assertEqual(info["backend"], "cxx")
        self.assertEqual(info["abi"], build_runtime.ABI)
        self.assertEqual(info["api"], build_runtime.ANDROID_API)
        self.assertEqual(info["linkage"], "static")
        self.assertEqual(info["ffmpeg_version"], build_runtime.MOVIE_CODEC_VERSION)
        self.assertEqual(
            info["ffmpeg_source_sha256"], build_runtime.FFMPEG_SOURCE_SHA256
        )
        self.assertEqual(
            info["ffmpeg_script_sha256"],
            build_runtime.sha256_file(ANDROID / "build_movie_codec.sh"),
        )
        self.assertEqual(info["ffmpeg_cache_key"], cache_key)
        self.assertEqual(info["ndk_revision"], build_runtime.ndk_revision(self.ndk))
        self.assertEqual(info["source_commit"], build_runtime.source_commit())
        self.assertEqual(info["player_version"], build_runtime.player_version())
        self.assertIn("cmake_version", info)
        artifact = info["artifact"]
        self.assertEqual(artifact["filename"], "libsystemnnn.so")
        self.assertEqual(artifact["size_bytes"], len(self.lib_bytes))
        self.assertEqual(artifact["sha256"], hashlib.sha256(self.lib_bytes).hexdigest())
        serialized = json.dumps(info)
        self.assertNotIn(str(self.base), serialized)
        self.assertNotIn(str(self.ndk), serialized)
        for value in artifact.values():
            if isinstance(value, str):
                self.assertFalse(value.startswith("/"), value)
        dist = self.copy_dist()
        for name in ("SHA256SUMS", "runtime.md"):
            (dist / name).unlink()
        result = run_verify(
            "--dist",
            dist,
            "--write-release",
            "--backend",
            "cxx",
            "--build-info",
            info_path,
            "--commit",
            info["source_commit"],
            "--ndk",
            self.ndk,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        runtime_text = (dist / "runtime.md").read_text(encoding="utf-8")
        self.assertIn(f"Toolchain-CMake: {info['cmake_version']}", runtime_text)
        self.assertIn("FFmpeg-Cache-Key: " + cache_key, runtime_text)
        verify = run_verify("--dist", dist, "--verify-dist", "--ndk", self.ndk)
        self.assertEqual(verify.returncode, 0, verify.stderr)

    def test_rust_backend_candidate_if_available(self):
        rust_lib = ROOT / "build" / "native-runtime" / "rust-dist" / "libsystemnnn.so"
        if not rust_lib.is_file() or not shutil.which("rustc") or not shutil.which("cargo"):
            self.skipTest("Rust candidate or toolchain not available")
        dist = Path(tempfile.mkdtemp(dir=self.base)) / "rust-dist"
        dist.mkdir()
        shutil.copyfile(rust_lib, dist / "libsystemnnn.so")
        result = run_verify(
            "--dist",
            dist,
            "--write-release",
            "--backend",
            "rust",
            "--commit",
            "c47315042faf18f579568b87c39d9d6b0ae7a2a9",
            "--ndk",
            self.ndk,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        runtime_text = (dist / "runtime.md").read_text(encoding="utf-8")
        self.assertIn("Backend: rust", runtime_text)
        self.assertIn(f"Toolchain-Rustc: rustc {build_runtime.RUST_VERSION}", runtime_text)
        self.assertIn(
            f"Toolchain-CargoNdk: cargo-ndk {build_runtime.CARGO_NDK_VERSION}",
            runtime_text,
        )
        verify = run_verify("--dist", dist, "--verify-dist", "--ndk", self.ndk)
        self.assertEqual(verify.returncode, 0, verify.stderr)


if __name__ == "__main__":
    unittest.main(verbosity=2)
