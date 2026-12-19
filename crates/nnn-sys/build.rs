//! Build glue for `nnn-sys`: configures and builds `platform/ffi` (which
//! aggregates the C++ core, render and scene static libraries into
//! `OUT_DIR/build/lib`) with the `cmake` crate, emits the link directives in
//! dependency order, and (only with the `regenerate-bindings` feature) runs
//! bindgen over `platform/ffi/emberfall_c.h`.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

/// Static libraries produced by `platform/ffi/CMakeLists.txt`, ordered so that
/// dependents precede their dependencies (static link order matters).
const STATIC_LIBS: &[&str] = &[
    "emberfall-ffi",
    "emberfall-scene",
    "emberfall-render",
    "nnn-dwq-core",
    "nnn-png-core",
    "nnn-image-core",
    "nnn-archive-core",
    "nnn-game-audio",
    "nnn-script-core",
];

const MOVIE_LIBS: &[&str] = &["avformat", "avcodec", "swscale", "swresample", "avutil"];

struct MovieCodec {
    root: PathBuf,
    link_static: bool,
}

fn main() {
    let manifest_dir =
        PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR is set"));
    let repo_root = manifest_dir
        .parent()
        .and_then(Path::parent)
        .expect("crates/nnn-sys must be two levels below the workspace root")
        .to_path_buf();
    let ffi_dir = repo_root.join("platform/ffi");
    #[cfg(feature = "regenerate-bindings")]
    let header = ffi_dir.join("emberfall_c.h");

    emit_rerun_if_changed(&repo_root);

    let target = env::var("TARGET").expect("TARGET is set");
    let host = env::var("HOST").expect("HOST is set");
    let profile = env::var("PROFILE").unwrap_or_else(|_| "debug".to_string());
    let build_type = match profile.as_str() {
        "release" => "Release",
        _ => "Debug",
    };

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR is set"));
    let mut cfg = cmake::Config::new(&ffi_dir);
    // `cmake` builds in `<out_dir>/build`; platform/ffi writes every archive
    // to `${CMAKE_BINARY_DIR}/lib`, i.e. `OUT_DIR/build/lib`.
    cfg.out_dir(&out_dir);
    cfg.define("CMAKE_BUILD_TYPE", build_type);

    let (ndk, android_platform, movie_codec) = if target.contains("android") {
        for var in [
            "ANDROID_NDK_HOME",
            "ANDROID_NDK_ROOT",
            "ANDROID_NDK",
            "NDK_HOME",
            "ANDROID_HOME",
            "ANDROID_SDK_ROOT",
            "CARGO_NDK_PLATFORM",
            "EMBERFALL_MOVIE_CODEC_ROOT",
            "EMBERFALL_MOVIE_CODEC_LINKAGE",
        ] {
            println!("cargo:rerun-if-env-changed={var}");
        }
        let ndk = locate_ndk()
            .expect("Android target requires the NDK (set ANDROID_NDK_HOME or ANDROID_HOME)");
        let codec = locate_movie_codec(&repo_root);
        let (abi, platform) = android_abi_and_platform(&target);
        cfg.define(
            "CMAKE_TOOLCHAIN_FILE",
            ndk.join("build/cmake/android.toolchain.cmake"),
        );
        cfg.define("ANDROID_ABI", abi);
        cfg.define("ANDROID_PLATFORM", &platform);
        // Phase 2: build the legacy C++ JNI archive (internal `ef_legacy_*`
        // symbols) so the Rust cdylib can export all Java_* trampolines.
        cfg.define("EMBERFALL_ANDROID_LEGACY_JNI", "ON");
        cfg.define("EMBERFALL_MOVIE_CODEC_ROOT", &codec.root);
        (Some(ndk), Some(platform), Some(codec))
    } else {
        (None, None, None)
    };

    cfg.build();

    let lib_dir = out_dir.join("build").join("lib");
    println!("cargo:rustc-link-search=native={}", lib_dir.display());

    if movie_codec.is_some() {
        // The legacy C++ JNI archive defines the `ef_legacy_*` functions called
        // by the Rust `Java_*` trampolines and depends on emberfall-scene, so
        // it precedes STATIC_LIBS on the link line.
        require_archive(&lib_dir, "emberfall-legacy-jni");
        println!("cargo:rustc-link-lib=static=emberfall-legacy-jni");
    }

    for lib in STATIC_LIBS {
        require_archive(&lib_dir, lib);
        println!("cargo:rustc-link-lib=static={lib}");
    }

    // zlib's CMake target `zlibstatic` emits libz.a; libpng's `png_static`
    // emits libpng16.a (with libpng.a usually present as a symlink).
    let png = ["png16", "png"]
        .into_iter()
        .find(|name| lib_dir.join(format!("lib{name}.a")).exists())
        .unwrap_or_else(|| {
            panic!(
                "neither libpng16.a nor libpng.a found in {}",
                lib_dir.display()
            )
        });
    println!("cargo:rustc-link-lib=static={png}");
    require_archive(&lib_dir, "z");
    println!("cargo:rustc-link-lib=static=z");

    if let Some(codec) = &movie_codec {
        // CMake builds the JNI archive only. The final Rust cdylib owns the
        // FFmpeg linkage, after the JNI objects that reference the codecs.
        println!(
            "cargo:rustc-link-search=native={}",
            codec.root.join("lib").display()
        );
        let kind = if codec.link_static { "static" } else { "dylib" };
        for lib in MOVIE_LIBS {
            println!("cargo:rustc-link-lib={kind}={lib}");
        }
        if codec.link_static {
            // Match the C++ player's static FFmpeg dependencies (libm below).
            println!("cargo:rustc-link-lib=atomic");
        }
    }

    let target_os = env::var("CARGO_CFG_TARGET_OS").expect("CARGO_CFG_TARGET_OS is set");
    match target_os.as_str() {
        "macos" => {
            // Apple's default C++ runtime is libc++.
            println!("cargo:rustc-link-lib=dylib=c++");
        }
        "linux" => {
            // Default Linux C++ toolchains (GCC and clang without -stdlib=libc++)
            // link against libstdc++; libm is separate from libc there.
            println!("cargo:rustc-link-lib=dylib=stdc++");
            println!("cargo:rustc-link-lib=dylib=m");
        }
        "android" => {
            let ndk = ndk.as_ref().expect("NDK path was resolved above");
            let platform = android_platform
                .as_deref()
                .expect("Android platform was resolved above");
            link_android_cxx_runtime(ndk, &host, &target, platform);
            // NDK system libraries used by the legacy JNI sources:
            // ANativeWindow_* (android), AndroidBitmap_* (jnigraphics),
            // __android_log_print (log); libm backs the C++ math calls.
            for lib in ["android", "jnigraphics", "log", "m"] {
                println!("cargo:rustc-link-lib=dylib={lib}");
            }
        }
        other => {
            println!(
                "cargo:warning=nnn-sys: target_os {other} has no C++ runtime link rule; \
                 the final linker must provide it"
            );
        }
    }

    #[cfg(feature = "regenerate-bindings")]
    regenerate_bindings(&header, &manifest_dir.join("src").join("bindings.rs"));
}

fn emit_rerun_if_changed(repo_root: &Path) {
    // platform/ffi/tests is intentionally not watched: EMBERFALL_FFI_BUILD_SMOKE
    // stays OFF and the smoke header executable is never part of the Rust build.
    for rel in [
        "platform/ffi/CMakeLists.txt",
        "platform/ffi/emberfall_c.h",
        "platform/ffi/emberfall_render_backend.h",
        "platform/ffi/emberfall_c.cpp",
        "core/CMakeLists.txt",
        "core/cmake",
        "core/include",
        "core/src",
        "core/third_party",
        "platform/render/CMakeLists.txt",
        "platform/render/include",
        "platform/render/src",
        "platform/scene/CMakeLists.txt",
        "platform/scene/include",
        "platform/scene/src",
        "platform/android/player",
    ] {
        let path = repo_root.join(rel);
        if path.exists() {
            println!("cargo:rerun-if-changed={}", path.display());
        }
    }
}

fn locate_movie_codec(repo_root: &Path) -> MovieCodec {
    let link_static = match env::var("EMBERFALL_MOVIE_CODEC_LINKAGE").as_deref() {
        Ok("static") => true,
        Ok("shared") | Err(env::VarError::NotPresent) => false,
        _ => panic!("EMBERFALL_MOVIE_CODEC_LINKAGE must be shared or static"),
    };
    let (version, suffix) = if link_static {
        ("8.1.3-static", "a")
    } else {
        ("8.1.3", "so")
    };
    let root = match env::var_os("EMBERFALL_MOVIE_CODEC_ROOT") {
        Some(value) if !value.is_empty() => PathBuf::from(value),
        _ => repo_root
            .join("build/tyranor/movie-codec-arm64")
            .join(version),
    };
    let check = |file: PathBuf| {
        assert!(
            file.is_file(),
            "Missing FFmpeg input {}. Run platform/android/build_player.py with the requested \
             linkage or set EMBERFALL_MOVIE_CODEC_ROOT to its matching prefix.",
            file.display(),
        );
        println!("cargo:rerun-if-changed={}", file.display());
    };
    check(root.join("include/libavcodec/avcodec.h"));
    for lib in MOVIE_LIBS {
        check(root.join(format!("lib/lib{lib}.{suffix}")));
    }
    MovieCodec { root, link_static }
}

fn require_archive(lib_dir: &Path, name: &str) {
    let archive = lib_dir.join(format!("lib{name}.a"));
    assert!(
        archive.exists(),
        "expected static library {} was not produced by the CMake build",
        archive.display()
    );
}

fn locate_ndk() -> Option<PathBuf> {
    let has_toolchain = |dir: &Path| dir.join("build/cmake/android.toolchain.cmake").is_file();

    for var in [
        "ANDROID_NDK_HOME",
        "ANDROID_NDK_ROOT",
        "ANDROID_NDK",
        "NDK_HOME",
    ] {
        if let Some(value) = env::var_os(var) {
            let candidate = PathBuf::from(value);
            if has_toolchain(&candidate) {
                return Some(candidate);
            }
        }
    }

    let mut sdk_roots = Vec::new();
    for var in ["ANDROID_HOME", "ANDROID_SDK_ROOT"] {
        if let Some(value) = env::var_os(var) {
            sdk_roots.push(PathBuf::from(value));
        }
    }
    if let Some(home) = env::var_os("HOME") {
        sdk_roots.push(PathBuf::from(home).join("Library/Android/sdk"));
    }

    for sdk in sdk_roots {
        let ndk_root = sdk.join("ndk");
        let entries = match fs::read_dir(&ndk_root) {
            Ok(entries) => entries,
            Err(_) => continue,
        };
        let mut candidates: Vec<PathBuf> = entries
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .filter(|path| has_toolchain(path))
            .collect();
        candidates.sort();
        if let Some(latest) = candidates.pop() {
            return Some(latest);
        }
    }

    None
}

fn android_abi_and_platform(target: &str) -> (&'static str, String) {
    let abi = if target.starts_with("aarch64-linux-android") {
        "arm64-v8a"
    } else if target.starts_with("armv7") || target.starts_with("thumbv7neon") {
        "armeabi-v7a"
    } else if target.starts_with("x86_64-linux-android") {
        "x86_64"
    } else if target.starts_with("i686-linux-android") {
        "x86"
    } else {
        panic!("unsupported Android target: {target}");
    };

    // cargo-ndk -p 26 corresponds to Android 8.0 (minSdk 26 in the manifest).
    let platform = env::var("CARGO_NDK_PLATFORM")
        .ok()
        .filter(|value| !value.is_empty())
        .map(|value| {
            if value.starts_with("android-") {
                value
            } else {
                format!("android-{value}")
            }
        })
        .or_else(|| env::var("ANDROID_PLATFORM").ok())
        .unwrap_or_else(|| "android-26".to_string());

    (abi, platform)
}

fn link_android_cxx_runtime(ndk: &Path, host: &str, target: &str, platform: &str) {
    let host_tag = if host.contains("darwin") {
        "darwin-x86_64"
    } else if host.contains("linux") {
        "linux-x86_64"
    } else if host.contains("windows") {
        "windows-x86_64"
    } else {
        panic!("unsupported NDK host: {host}");
    };
    let prebuilt = ndk.join("toolchains/llvm/prebuilt").join(host_tag);

    let (sysroot_triple, llvm_arch) = if target.starts_with("aarch64-linux-android") {
        ("aarch64-linux-android", "aarch64")
    } else if target.starts_with("armv7") || target.starts_with("thumbv7neon") {
        ("arm-linux-androideabi", "arm")
    } else if target.starts_with("x86_64-linux-android") {
        ("x86_64-linux-android", "x86_64")
    } else if target.starts_with("i686-linux-android") {
        ("i686-linux-android", "i386")
    } else {
        panic!("unsupported Android target: {target}");
    };

    let sysroot_lib = prebuilt.join("sysroot/usr/lib").join(sysroot_triple);

    // The API-level directory (e.g. .../aarch64-linux-android/26) must be
    // searched before the top-level triple directory: it holds the stub shared
    // libraries (libc.so, libm.so, libdl.so, liblog.so). Without it, -ldl
    // resolves to NDK r28's top-level libdl.a, whose libdl_static.o member is
    // LLVM bitcode that ld.lld rejects with "Invalid record". C++ archives live
    // in the top-level directory and are found there next.
    let api = platform.strip_prefix("android-").unwrap_or(platform);
    let api_lib = sysroot_lib.join(api);
    if api_lib.is_dir() {
        println!("cargo:rustc-link-search=native={}", api_lib.display());
    }
    println!("cargo:rustc-link-search=native={}", sysroot_lib.display());

    // libunwind.a ships with the clang resource directory:
    // <prebuilt>/lib/clang/<version>/lib/linux/<llvm_arch>/libunwind.a
    let clang_lib_root = prebuilt.join("lib/clang");
    let unwind_dir = fs::read_dir(&clang_lib_root)
        .ok()
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .map(|version_dir| version_dir.join("lib/linux").join(llvm_arch))
        .filter(|dir| dir.join("libunwind.a").is_file())
        .max()
        .expect("libunwind.a not found in the NDK clang resource directory");
    println!("cargo:rustc-link-search=native={}", unwind_dir.display());

    // Static C++ runtime so libsystemnnn.so does not gain a
    // libc++_shared.so DT_NEEDED entry. Order: libc++ -> libc++abi -> libunwind.
    println!("cargo:rustc-link-lib=static=c++_static");
    println!("cargo:rustc-link-lib=static=c++abi");
    println!("cargo:rustc-link-lib=static=unwind");
}

#[cfg(feature = "regenerate-bindings")]
fn regenerate_bindings(header: &Path, out_path: &Path) {
    println!("cargo:rerun-if-changed={}", header.display());

    let bindings = bindgen::Builder::default()
        .header(header.to_string_lossy().into_owned())
        .clang_arg("-std=c11")
        .allowlist_function("ef_.*")
        .allowlist_type("ef_.*")
        .allowlist_var("EF_.*")
        .allowlist_recursively(true)
        // Keep C header names (`EF_STATUS_OK`, ...) instead of bindgen's
        // default `ef_status_EF_STATUS_OK` prefixing, and format with the
        // bundled prettyplease so regeneration does not depend on rustfmt.
        .prepend_enum_name(false)
        .formatter(bindgen::Formatter::Prettyplease)
        .generate()
        .expect(
            "bindgen failed to parse platform/ffi/emberfall_c.h; \
             ensure libclang is installed (LIBCLANG_PATH may be required)",
        );

    bindings
        .write_to_file(out_path)
        .unwrap_or_else(|error| panic!("failed to write {}: {error}", out_path.display()));
}
