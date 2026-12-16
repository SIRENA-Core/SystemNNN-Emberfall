cmake_minimum_required(VERSION 3.16)
project(emberfall_ffi LANGUAGES C CXX)

set(BUILD_TESTING OFF CACHE BOOL "" FORCE)
set(CMAKE_POSITION_INDEPENDENT_CODE ON)

# Collect every static library into one directory for the Rust linker.
set(CMAKE_ARCHIVE_OUTPUT_DIRECTORY "${CMAKE_BINARY_DIR}/lib")
set(CMAKE_LIBRARY_OUTPUT_DIRECTORY "${CMAKE_BINARY_DIR}/lib")

add_subdirectory("${CMAKE_CURRENT_SOURCE_DIR}/../../core" "${CMAKE_BINARY_DIR}/nnn-core")
add_subdirectory("${CMAKE_CURRENT_SOURCE_DIR}/../render" "${CMAKE_BINARY_DIR}/nnn-render")
add_subdirectory("${CMAKE_CURRENT_SOURCE_DIR}/../scene" "${CMAKE_BINARY_DIR}/nnn-scene")

add_library(emberfall-ffi STATIC
    emberfall_c.cpp
    emberfall_scene.cpp
    emberfall_save.cpp
    emberfall_audio.cpp
)
target_include_directories(emberfall-ffi PUBLIC "${CMAKE_CURRENT_SOURCE_DIR}")
target_compile_features(emberfall-ffi PUBLIC cxx_std_17)
target_link_libraries(emberfall-ffi PUBLIC emberfall-scene)
set_target_properties(emberfall-ffi PROPERTIES CXX_EXTENSIONS OFF POSITION_INDEPENDENT_CODE ON)

option(EMBERFALL_FFI_BUILD_SMOKE "Build the C header smoke executable" OFF)
if(EMBERFALL_FFI_BUILD_SMOKE)
    add_executable(emberfall-ffi-header-smoke tests/header_smoke.c)
    target_link_libraries(emberfall-ffi-header-smoke PRIVATE emberfall-ffi)
    set_target_properties(emberfall-ffi-header-smoke PROPERTIES
        C_STANDARD 11 C_STANDARD_REQUIRED ON C_EXTENSIONS OFF)
endif()

# Phase 2: legacy C++ JNI implementation (player/ui_preview/movie) compiled with
# internalised `ef_legacy_*` entry points. The Rust cdylib links this archive
# and exports the public `Java_com_tyranor_runtime_systemnnn_*` trampolines.
# Off by default so host builds and the baseline C++ `systemnnn` target are
# unaffected.
option(EMBERFALL_ANDROID_LEGACY_JNI "Build the legacy C++ JNI static library for the Rust Android cdylib" OFF)
set(EMBERFALL_MOVIE_CODEC_ROOT "" CACHE PATH "FFmpeg root containing include/ and lib/ (required for EMBERFALL_ANDROID_LEGACY_JNI)")
if(EMBERFALL_ANDROID_LEGACY_JNI)
    if(EMBERFALL_MOVIE_CODEC_ROOT STREQUAL "")
        message(FATAL_ERROR
            "EMBERFALL_ANDROID_LEGACY_JNI=ON requires EMBERFALL_MOVIE_CODEC_ROOT=<FFmpeg root with include/ and lib/>")
    endif()
    if(NOT EXISTS "${EMBERFALL_MOVIE_CODEC_ROOT}/include/libavcodec/avcodec.h")
        message(FATAL_ERROR
            "EMBERFALL_MOVIE_CODEC_ROOT=${EMBERFALL_MOVIE_CODEC_ROOT} does not contain include/libavcodec/avcodec.h; "
            "run platform/android/build_player.py or point it at the FFmpeg 8.1.3 arm64 prefix")
    endif()
    set(EMBERFALL_PLAYER_SOURCE_DIR "${CMAKE_CURRENT_SOURCE_DIR}/../android/player")
    add_library(emberfall-legacy-jni STATIC
        "${EMBERFALL_PLAYER_SOURCE_DIR}/player_jni.cpp"
        "${EMBERFALL_PLAYER_SOURCE_DIR}/ui_preview_jni.cpp"
        "${EMBERFALL_PLAYER_SOURCE_DIR}/movie_jni.cpp"
    )
    target_compile_features(emberfall-legacy-jni PRIVATE cxx_std_17)
    target_compile_definitions(emberfall-legacy-jni PRIVATE EF_LEGACY_JNI=1 EF_GPU_PRESENTER=1)
    set_target_properties(emberfall-legacy-jni PROPERTIES
        CXX_EXTENSIONS OFF POSITION_INDEPENDENT_CODE ON)
    target_include_directories(emberfall-legacy-jni PRIVATE
        "${EMBERFALL_PLAYER_SOURCE_DIR}"
        "${CMAKE_CURRENT_SOURCE_DIR}/../scene/include"
        "${CMAKE_CURRENT_SOURCE_DIR}/../render/include"
        "${CMAKE_CURRENT_SOURCE_DIR}/../../core/include"
        "${EMBERFALL_MOVIE_CODEC_ROOT}/include"
    )
    target_link_libraries(emberfall-legacy-jni PRIVATE emberfall-scene android jnigraphics log)
endif()
