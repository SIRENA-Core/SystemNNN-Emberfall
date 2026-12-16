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
