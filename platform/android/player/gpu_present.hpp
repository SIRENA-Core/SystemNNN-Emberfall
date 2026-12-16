#pragma once

#include "emberfall/render.hpp"

struct ANativeWindow;

namespace emberfall::android {

// Phase 2b: optional wgpu presenter (Rust cdylib, crates/emberfall-gpu).
// `EF_GPU_PRESENTER` is defined only for the Rust legacy-JNI static library
// (platform/ffi/CMakeLists.txt); the baseline C++ `systemnnn` build keeps the
// inline no-ops below so its software presentation path is unchanged.
#ifdef EF_GPU_PRESENTER
extern "C" int ef_android_wgpu_present(void* window,const unsigned char* rgb,unsigned width,unsigned height);
extern "C" void ef_android_wgpu_release(void* window);

inline bool try_gpu_present(ANativeWindow* window,const emberfall::render::Surface& frame) noexcept {
    if (!window || frame.width==0 || frame.height==0 || frame.rgb.empty()) return false;
    return ef_android_wgpu_present(window,frame.rgb.data(),frame.width,frame.height)!=0;
}

inline void release_gpu_surface(ANativeWindow* window) noexcept {
    if (window) ef_android_wgpu_release(window);
}
#else
inline bool try_gpu_present(ANativeWindow*,const emberfall::render::Surface&) noexcept { return false; }
inline void release_gpu_surface(ANativeWindow*) noexcept {}
#endif

}
