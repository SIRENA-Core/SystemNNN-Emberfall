#pragma once

#include <cstddef>

struct ANativeWindow;

namespace emberfall::android {

// Phase 2b/3: optional wgpu presenter (Rust cdylib, crates/emberfall-gpu).
// `EF_GPU_PRESENTER` is defined only for the Rust legacy-JNI static library
// (platform/ffi/CMakeLists.txt); the baseline C++ `systemnnn` build keeps the
// inline no-ops below so its software presentation path is unchanged.
// The helpers are templates over the frame/surface types so this header has no
// include dependency on the scene/render headers (SurfaceBindingTest includes
// surface_binding.hpp with no include paths).
#ifdef EF_GPU_PRESENTER
extern "C" int ef_android_wgpu_present(void* window,const unsigned char* rgb,unsigned width,unsigned height);
extern "C" void ef_android_wgpu_release(void* window);
// Phase 3 story composition: scene ⊕ message plane offscreen clean texture,
// clean ⊕ floating display-only overlay, cached plane uploads by revision.
extern "C" int ef_android_wgpu_present_story(void* window,unsigned width,unsigned height,
    const unsigned char* scene_rgb,const unsigned char* plane_rgba,unsigned has_plane,
    const unsigned char* floating_rgba,unsigned long long plane_revision);
// Copies the last presented story clean texture back as RGB8 (thumbnail RTT).
extern "C" int ef_android_gpu_readback_clean(unsigned char* out_rgb,unsigned long long len,
    unsigned* out_width,unsigned* out_height);

template<class SurfaceT>
inline bool try_gpu_present(ANativeWindow* window,const SurfaceT& frame) noexcept {
    if (!window || frame.width==0 || frame.height==0 || frame.rgb.empty()) return false;
    return ef_android_wgpu_present(window,frame.rgb.data(),frame.width,frame.height)!=0;
}

template<class GpuFrame>
inline bool try_gpu_present_story(ANativeWindow* window,const GpuFrame& frame) noexcept {
    if (!window || !frame.eligible || !frame.scene || frame.scene->width==0 || frame.scene->height==0)
        return false;
    const std::size_t pixels=static_cast<std::size_t>(frame.scene->width)*frame.scene->height;
    if (frame.scene->rgb.size()<pixels*3) return false;
    const unsigned char* plane=nullptr;
    const unsigned char* floating=nullptr;
    if (frame.has_plane) {
        if (!frame.plane || frame.plane->rgba.size()<pixels*4) return false;
        plane=frame.plane->rgba.data();
    }
    if (frame.has_floating) {
        if (!frame.plane || frame.plane->floating_rgba.size()<pixels*4) return false;
        floating=frame.plane->floating_rgba.data();
    }
    return ef_android_wgpu_present_story(window,frame.scene->width,frame.scene->height,
        frame.scene->rgb.data(),plane,frame.has_plane?1U:0U,floating,
        static_cast<unsigned long long>(frame.plane_revision))!=0;
}

template<class SurfaceT>
inline bool try_gpu_readback_clean(SurfaceT& out) {
    out={};
    unsigned width=0,height=0;
    // Probe: valid clean state fills the dimensions even though capacity is 0.
    (void)ef_android_gpu_readback_clean(nullptr,0,&width,&height);
    if (!width || !height || width>8192U || height>8192U) return false;
    try {
        SurfaceT surface;
        surface.width=width; surface.height=height;
        surface.rgb.resize(static_cast<std::size_t>(width)*height*3);
        unsigned actual_width=0,actual_height=0;
        if (!ef_android_gpu_readback_clean(surface.rgb.data(),
                static_cast<unsigned long long>(surface.rgb.size()),&actual_width,&actual_height) ||
            actual_width!=width || actual_height!=height)
            return false;
        out=std::move(surface);
        return true;
    } catch (...) {
        return false;
    }
}

inline void release_gpu_surface(ANativeWindow* window) noexcept {
    if (window) ef_android_wgpu_release(window);
}
#else
template<class SurfaceT>
inline bool try_gpu_present(ANativeWindow*,const SurfaceT&) noexcept { return false; }
template<class GpuFrame>
inline bool try_gpu_present_story(ANativeWindow*,const GpuFrame&) noexcept { return false; }
template<class SurfaceT>
inline bool try_gpu_readback_clean(SurfaceT&) noexcept { return false; }
inline void release_gpu_surface(ANativeWindow*) noexcept {}
#endif

}
