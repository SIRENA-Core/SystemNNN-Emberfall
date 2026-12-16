#!/usr/bin/env bash
# Build host: x86-64 Linux/WSL with the Linux Android NDK, or macOS (arm64/x86_64)
# with the Darwin Android NDK LLVM toolchain.
set -euo pipefail

if [[ $# -lt 3 || $# -gt 4 ]]; then
    printf 'Usage: %s <ffmpeg-source.tar.gz> <ndk> <prefix> [shared|static]\n' "${0##*/}" >&2
    exit 2
fi

archive=$1
ndk_arg=$2
prefix_arg=$3
linkage=${4:-shared}
case "$linkage" in
    shared) library_options=(--enable-shared --disable-static) ;;
    static) library_options=(--disable-shared --enable-static) ;;
    *) printf 'Expected FFmpeg linkage shared or static, got %s\n' "$linkage" >&2; exit 2 ;;
esac

script_path=$0
case "$script_path" in
    */*) ;;
    *) script_path=$(command -v "$script_path" || printf '%s' "$script_path") ;;
esac
script_dir=$(CDPATH= cd -- "$(dirname -- "$script_path")" && pwd -P)
script_path="$script_dir/$(basename -- "$script_path")"

archive=$(CDPATH= cd -- "$(dirname -- "$archive")" && pwd -P)/$(basename -- "$archive")
if [[ ! -f "$archive" ]]; then
    printf 'FFmpeg source archive not found: %s\n' "$archive" >&2
    exit 2
fi
if [[ ! -d "$ndk_arg" ]]; then
    printf 'Android NDK not found: %s\n' "$ndk_arg" >&2
    exit 2
fi
ndk=$(CDPATH= cd -- "$ndk_arg" && pwd -P)
mkdir -p -- "$prefix_arg"
prefix=$(CDPATH= cd -- "$prefix_arg" && pwd -P)
source_dir="$prefix/source"
build_dir="$prefix/obj"
lock_file="$prefix/.emberfall-build.lock"

case "$(uname -s)" in
    Darwin) host_candidates=(darwin-x86_64 linux-x86_64) ;;
    Linux) host_candidates=(linux-x86_64 darwin-x86_64) ;;
    *) host_candidates=(linux-x86_64 darwin-x86_64) ;;
esac
llvm=""
for host in "${host_candidates[@]}"; do
    if [[ -d "$ndk/toolchains/llvm/prebuilt/$host/bin" ]]; then
        llvm="$ndk/toolchains/llvm/prebuilt/$host/bin"
        break
    fi
done
if [[ -z "$llvm" ]]; then
    printf 'No supported NDK LLVM prebuilt (linux-x86_64/darwin-x86_64) under %s\n' "$ndk" >&2
    exit 2
fi
for tool in aarch64-linux-android26-clang llvm-ar llvm-nm llvm-ranlib llvm-strip; do
    if [[ ! -x "$llvm/$tool" ]]; then
        printf 'Missing NDK tool: %s\n' "$llvm/$tool" >&2
        exit 2
    fi
done

staging=""
lock_dir_owned=""
cleanup() {
    if [[ -n "$staging" ]]; then
        rm -rf -- "$staging" || true
        staging=""
    fi
    if [[ -n "$lock_dir_owned" ]]; then
        rm -rf -- "$lock_dir_owned" || true
        lock_dir_owned=""
    fi
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
trap 'exit 129' HUP

acquire_mkdir_lock() {
    local lock_dir="$prefix/.emberfall-build.lock.d"
    local attempts=0
    local owner=""
    while ! mkdir -- "$lock_dir" 2>/dev/null; do
        if [[ -f "$lock_dir/pid" ]]; then
            owner=$(cat -- "$lock_dir/pid" 2>/dev/null || true)
            if [[ -n "$owner" ]] && ! kill -0 "$owner" 2>/dev/null; then
                rm -rf -- "$lock_dir" || true
                attempts=0
                continue
            fi
        else
            attempts=$((attempts + 1))
            if [[ $attempts -ge 30 ]]; then
                rm -rf -- "$lock_dir" || true
                attempts=0
                continue
            fi
        fi
        sleep 1
    done
    printf '%s\n' "$$" > "$lock_dir/pid"
    lock_dir_owned=$lock_dir
}

acquire_lock() {
    if [[ -n "${EMBERFALL_BUILD_LOCK_HELD:-}" ]]; then
        return 0
    fi
    if command -v flock >/dev/null 2>&1; then
        exec 9>"$lock_file"
        flock 9
        return 0
    fi
    # Hold an fcntl flock in an inherited descriptor; the kernel releases it if
    # this script exits or is killed, so no stale lock directory is left behind.
    # A lock held across exec survives because the descriptor is inheritable and
    # re-executed bash skips acquisition via EMBERFALL_BUILD_LOCK_HELD.
    if command -v python3 >/dev/null 2>&1; then
        export EMBERFALL_BUILD_LOCK_HELD=1
        exec python3 -c '
import fcntl, os, sys
lock_path = sys.argv[1]
script = sys.argv[2]
args = sys.argv[3:]
fd = os.open(lock_path, os.O_RDWR | os.O_CREAT, 0o600)
fcntl.flock(fd, fcntl.LOCK_EX)
os.set_inheritable(fd, True)
os.environ["EMBERFALL_BUILD_LOCK_HELD"] = "1"
os.execvp("bash", ["bash", script] + args)
' "$lock_file" "$script_path" "$@"
    fi
    acquire_mkdir_lock
}
acquire_lock "$@"

# A killed extraction can leave behind its temporary directory.
for stale in "$prefix"/.source.????????; do
    if [[ -d "$stale" && ! -L "$stale" && "${stale##*/}" =~ ^\.source\.[[:alnum:]]{8}$ ]]; then
        rm -rf -- "$stale"
    fi
done
if [[ -L "$source_dir" || ! -f "$source_dir/.emberfall-extracted" || ! -f "$source_dir/configure" ]]; then
    staging=$(mktemp -d "$prefix/.source.XXXXXXXX")
    [[ "$staging" == "$prefix"/.source.* && -d "$staging" ]]
    mkdir "$staging/tree"
    tar -xzf "$archive" --strip-components=1 -C "$staging/tree"
    [[ -f "$staging/tree/configure" ]]
    touch "$staging/tree/.emberfall-extracted"
    # Invalidate configuration before publishing the new tree, including on an interrupted build.
    rm -f -- "$build_dir/ffbuild/emberfall-options"
    if [[ -e "$source_dir" || -L "$source_dir" ]]; then
        previous=$(mktemp -d "$prefix/source-previous.XXXXXXXX")
        # $previous/source does not exist yet, so a plain rename works on BSD and GNU mv.
        mv -- "$source_dir" "$previous/source"
    fi
    # $source_dir was absent or just displaced, so this is also a plain rename.
    mv -- "$staging/tree" "$source_dir"
    rm -rf -- "$staging"
    staging=""
fi
mkdir -p "$build_dir"
cd "$build_dir"
options=(
    --prefix="$prefix"
    --arch=aarch64 --target-os=android --enable-cross-compile
    --cc="$llvm/aarch64-linux-android26-clang" --ar="$llvm/llvm-ar"
    --nm="$llvm/llvm-nm" --ranlib="$llvm/llvm-ranlib" --strip="$llvm/llvm-strip"
    --extra-ldflags=-Wl,-z,max-page-size=16384
    "${library_options[@]}" --enable-pic --disable-autodetect
    --disable-everything --disable-programs --disable-doc --disable-network
    --disable-avfilter --disable-avdevice --enable-swscale --enable-swresample
    # MPEG-PS without a program map uses the elementary-video demuxer to identify its video codec.
    --enable-demuxer=asf,mpegps,mpegvideo --enable-protocol=file
    --enable-parser=mpegvideo,mpegaudio
    --enable-decoder=wmv3,vc1,wmav2,wmapro,msmpeg4v3,mpeg1video,mpeg2video,mp2
)
if [[ ! -f ffbuild/config.mak ]] || ! cmp -s ffbuild/emberfall-options <(printf '%s\n' "${options[@]}"); then
    if [[ -f ffbuild/config.mak ]]; then make -s distclean; fi
    "$source_dir/configure" "${options[@]}"
    printf '%s\n' "${options[@]}" > ffbuild/emberfall-options
fi
make -s -j6
make -s install

# Keep a displaced tree until extraction, configuration and installation succeed.
for previous in "$prefix"/source-previous.????????; do
    if [[ -d "$previous" && ! -L "$previous" && "${previous##*/}" =~ ^source-previous\.[[:alnum:]]{8}$ ]]; then
        rm -rf -- "$previous"
    fi
done
