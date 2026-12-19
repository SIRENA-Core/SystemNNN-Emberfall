#!/usr/bin/env python3
"""Generate the Rust JNI trampolines for the Phase 2 Android cdylib.

Parses every `static native` declaration in

    platform/android/player/java/NativeGame.java
    platform/android/player/java/NativeUiPreview.java
    platform/android/player/java/MoviePlayback.java

and emits `crates/emberfall-android/src/legacy_trampolines.rs`. Each generated
`#[no_mangle] pub unsafe extern "system" fn Java_com_tyranor_runtime_systemnnn_*`
forwards its arguments unchanged to the matching legacy C++ implementation
compiled with `EF_LEGACY_JNI` (`ef_legacy_*`).

Usage:
    python3 platform/ffi/tools/gen_jni_trampolines.py          # (re)generate
    python3 platform/ffi/tools/gen_jni_trampolines.py --check  # verify in sync
    python3 platform/ffi/tools/gen_jni_trampolines.py --symbols
"""
from __future__ import annotations

import argparse
import difflib
import re
import sys
from pathlib import Path
from typing import NamedTuple

ROOT = Path(__file__).resolve().parents[3]
JAVA_DIR = ROOT / "platform/android/player/java"
DEFAULT_OUTPUT = ROOT / "crates/emberfall-android/src/legacy_trampolines.rs"

CLASSES = ("NativeGame", "NativeUiPreview", "MoviePlayback")
# TYN's 158 NativeGame methods plus the standalone open/openWithRuntime pair.
EXPECTED_COUNTS = {"NativeGame": 160, "NativeUiPreview": 20, "MoviePlayback": 8}
# Extra legacy C++ exports exist without a Java declaration (for example
# copyStoryFrame/takeScreenLayer); only Java-declared methods get trampolines.
JNI_PACKAGE_PREFIX = "Java_com_tyranor_runtime_systemnnn_"
LEGACY_PREFIX = "ef_legacy_"
POINTER_TYPE = "*mut ::core::ffi::c_void"

PRIMITIVE_TYPES = {
    "void": "()",
    "boolean": "u8",
    "byte": "i8",
    "char": "u16",
    "short": "i16",
    "int": "i32",
    "long": "i64",
    "float": "f32",
    "double": "f64",
}

# Rust keywords (strict + reserved, including 2024-edition reserved words) that
# cannot be used as plain parameter identifiers.
RUST_KEYWORDS = frozenset(
    """
    as async await break const continue crate dyn else enum extern false fn for
    gen if impl in let loop match mod move mut pub ref return self Self static
    struct super trait true try type unsafe use where while
    abstract become box do final macro override priv typeof unsized virtual yield
    """.split()
)

DECL_RE = re.compile(
    r"\bnative\s+"
    r"(?P<ret>[A-Za-z_$][\w$.]*(?:\s*\[\s*\])*)\s+"
    r"(?P<name>[A-Za-z_$][\w$]*)\s*"
    r"\((?P<params>[^)]*)\)\s*;",
    re.S,
)
COMMENT_RE = re.compile(r"//[^\n]*|/\*.*?\*/", re.S)
ANNOTATION_RE = re.compile(r"@[A-Za-z_$][\w$.]*(?:\([^)]*\))?")
PARAM_RE = re.compile(
    r"^(?P<type>[A-Za-z_$][\w$.]*(?:\s*\[\s*\])*)\s+(?P<name>[A-Za-z_$][\w$]*)$"
)


class Method(NamedTuple):
    java_class: str
    name: str
    return_type: str
    params: tuple[tuple[str, str], ...]  # (normalized Java type, Java name or "")

    @property
    def symbol(self) -> str:
        return f"{JNI_PACKAGE_PREFIX}{self.java_class}_{self.name}"

    @property
    def legacy_symbol(self) -> str:
        return f"{LEGACY_PREFIX}{self.java_class}_{self.name}"


def strip_comments(text: str) -> str:
    return COMMENT_RE.sub(lambda match: "\n" * match.group(0).count("\n"), text)


def normalize_type(java_type: str) -> str:
    return re.sub(r"\s+", "", java_type)


def parse_params(raw: str) -> tuple[tuple[str, str], ...]:
    params: list[tuple[str, str]] = []
    for item in raw.split(","):
        item = ANNOTATION_RE.sub(" ", item).strip()
        if not item:
            continue
        item = re.sub(r"\bfinal\s+", "", item)
        match = PARAM_RE.match(item)
        if not match:
            raise ValueError(f"cannot parse Java native parameter: {item!r}")
        params.append((normalize_type(match.group("type")), match.group("name")))
    return tuple(params)


def parse_java_file(java_class: str, path: Path) -> list[Method]:
    stripped = strip_comments(path.read_text(encoding="utf-8"))
    methods = []
    for match in DECL_RE.finditer(stripped):
        methods.append(
            Method(
                java_class=java_class,
                name=match.group("name"),
                return_type=normalize_type(match.group("ret")),
                params=parse_params(match.group("params")),
            )
        )
    native_words = len(re.findall(r"\bnative\b", stripped))
    if native_words != len(methods):
        raise ValueError(
            f"{path.name}: found {native_words} 'native' tokens but parsed "
            f"{len(methods)} declarations; update the parser"
        )
    return methods


def parse_declarations(check_counts: bool = True) -> list[Method]:
    all_methods: list[Method] = []
    counts: dict[str, int] = {}
    for java_class in CLASSES:
        path = JAVA_DIR / f"{java_class}.java"
        methods = parse_java_file(java_class, path)
        names = [method.name for method in methods]
        duplicates = sorted({name for name in names if names.count(name) > 1})
        if duplicates:
            raise ValueError(f"{java_class}.java has overloaded native methods: {duplicates}")
        counts[java_class] = len(methods)
        all_methods.extend(methods)
    if check_counts and counts != EXPECTED_COUNTS:
        raise ValueError(
            f"Java native declaration counts changed: got {counts}, "
            f"expected {EXPECTED_COUNTS} (total {sum(EXPECTED_COUNTS.values())})"
        )
    return all_methods


def rust_type(java_type: str) -> str:
    return PRIMITIVE_TYPES.get(java_type, POINTER_TYPE)


def rust_param_name(java_name: str, index: int, used: set[str]) -> str:
    name = java_name
    if not name or not re.fullmatch(r"[A-Za-z_][A-Za-z0-9_]*", name):
        name = f"arg{index}"
    if name in RUST_KEYWORDS or name in ("env", "class") or name in used:
        name = f"arg_{name}"
    suffix = 1
    base = name
    while name in used:
        suffix += 1
        name = f"{base}_{suffix}"
    used.add(name)
    return name


def render_method(method: Method) -> str:
    used = {"env", "class"}
    params = [("env", POINTER_TYPE), ("class", POINTER_TYPE)]
    for index, (java_type, java_name) in enumerate(method.params):
        params.append((rust_param_name(java_name, index, used), rust_type(java_type)))
    result = rust_type(method.return_type)
    lines = [
        "#[no_mangle]",
        f'pub unsafe extern "system" fn {method.symbol}(',
    ]
    for name, param_type in params:
        lines.append(f"    {name}: {param_type},")
    if result == "()":
        lines.append(") {")
        result_signature = ""
    else:
        lines.append(f") -> {result} {{")
        result_signature = f" -> {result}"
    lines.extend(
        [
            '    unsafe extern "C" {',
            f'        #[link_name = "{method.legacy_symbol}"]',
            "        fn legacy(",
        ]
    )
    for name, param_type in params:
        lines.append(f"            {name}: {param_type},")
    lines.append(f"        ){result_signature};")
    lines.extend(
        [
            "    }",
            f"    unsafe {{ legacy({', '.join(name for name, _ in params)}) }}",
            "}",
        ]
    )
    return "\n".join(lines)


def render_file(methods: list[Method]) -> str:
    parts = [
        "// @generated by platform/ffi/tools/gen_jni_trampolines.py",
        "// Do not edit by hand; regenerate with:",
        "//   python3 platform/ffi/tools/gen_jni_trampolines.py",
        "//",
        "// Thin JNI trampolines: every Java-declared `static native` method in",
        "// NativeGame.java, NativeUiPreview.java and MoviePlayback.java is exported",
        "// under its `Java_com_tyranor_runtime_systemnnn_*` JNI name and forwarded",
        "// unchanged to the legacy C++ implementation compiled with EF_LEGACY_JNI",
        "// (`ef_legacy_*` symbols).",
        "",
        "#![allow(non_snake_case)]",
        "",
    ]
    for java_class in CLASSES:
        class_methods = [method for method in methods if method.java_class == java_class]
        parts.append(f"// ---- {java_class} ({len(class_methods)} methods) ----")
        parts.append("")
        for method in class_methods:
            parts.append(render_method(method))
            parts.append("")
    return "\n".join(parts).rstrip("\n") + "\n"


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument(
        "--output",
        type=Path,
        default=DEFAULT_OUTPUT,
        help=f"generated Rust file (default: {DEFAULT_OUTPUT.relative_to(ROOT)})",
    )
    parser.add_argument(
        "--check",
        action="store_true",
        help="compare the generated text with the committed file and fail on drift",
    )
    parser.add_argument(
        "--symbols",
        action="store_true",
        help="print the expected JNI symbol names and exit",
    )
    args = parser.parse_args()

    methods = parse_declarations()
    if args.symbols:
        for method in methods:
            print(method.symbol)
        return 0

    generated = render_file(methods)
    output = args.output
    counts = ", ".join(
        f"{java_class}={sum(1 for m in methods if m.java_class == java_class)}"
        for java_class in CLASSES
    )
    summary = f"{len(methods)} trampolines ({counts})"

    if args.check:
        if not output.is_file():
            print(f"error: {output} does not exist; run the generator", file=sys.stderr)
            return 1
        current = output.read_text(encoding="utf-8")
        if current == generated:
            print(f"OK: {output.relative_to(ROOT)} matches the generator ({summary})")
            return 0
        diff = difflib.unified_diff(
            current.splitlines(keepends=True),
            generated.splitlines(keepends=True),
            fromfile=str(output),
            tofile="generated",
        )
        print("".join(diff), file=sys.stderr, end="")
        print(
            f"error: {output} is stale ({summary}); rerun "
            "platform/ffi/tools/gen_jni_trampolines.py",
            file=sys.stderr,
        )
        return 1

    output.parent.mkdir(parents=True, exist_ok=True)
    output.write_text(generated, encoding="utf-8")
    print(f"wrote {output} ({summary}, {len(generated.splitlines())} lines)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
