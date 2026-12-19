#pragma once

#include <array>
#include <cstddef>
#include <cstdint>
#include <limits>
#include <vector>
// Pure C protocol header (platform/ffi): included by relative path so this
// header keeps working without the ffi include directory in the search path
// (SurfaceBindingTest compiles surface_binding.hpp with no include paths).
#include "../../ffi/emberfall_render_backend.h"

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
extern "C" int ef_android_wgpu_backend();
extern "C" void ef_android_wgpu_release(void* window);
// Phase 3 story composition: scene ⊕ message plane offscreen clean texture,
// clean ⊕ floating display-only overlay, cached plane uploads by revision.
extern "C" int ef_android_wgpu_present_story(void* window,unsigned width,unsigned height,
    const unsigned char* scene_rgb,const unsigned char* plane_rgba,unsigned has_plane,
    const unsigned char* floating_rgba,unsigned long long plane_revision);
// Copies the last presented story clean texture back as RGB8 (thumbnail RTT).
extern "C" int ef_android_gpu_readback_clean(unsigned char* out_rgb,unsigned long long len,
    unsigned* out_width,unsigned* out_height);
// The screen effect may consume an inline message. Otherwise the plane is
// blended after the scene. Floating controls are always display-only.
extern "C" int ef_android_wgpu_present_story_ops_v2(void* window,unsigned width,unsigned height,
    const ef_render_layer_op* ops,unsigned op_count,
    const unsigned char* plane_rgba,unsigned has_plane,
    const unsigned char* floating_rgba,unsigned long long plane_revision);

template<class SurfaceT>
inline bool try_gpu_present(ANativeWindow* window,const SurfaceT& frame) noexcept {
    if (!window || frame.width==0 || frame.height==0 || frame.rgb.empty()) return false;
    return ef_android_wgpu_present(window,frame.rgb.data(),frame.width,frame.height)!=0;
}

template<class GpuOp>
inline void fill_render_layer_op(ef_render_layer_op& out,const GpuOp& op) noexcept {
    out=ef_render_layer_op{};
    out.kind=static_cast<std::int32_t>(op.kind);
    if (op.texture) {
        out.texture_rgba=op.texture->pixels.rgba.data();
        out.texture_width=op.texture->pixels.width;
        out.texture_height=op.texture->pixels.height;
        out.has_mask=op.texture->has_mask?1:0;
    }
    out.texture_token=op.texture_token;
    out.content={op.content.x,op.content.y,op.content.width,op.content.height};
    out.source={op.source.x,op.source.y,op.source.width,op.source.height};
    out.destination={op.destination.x,op.destination.y,op.destination.width,op.destination.height};
    if (op.kind==EF_RENDER_OP_BLUR || op.kind==EF_RENDER_OP_BLUR_MASK) {
        out.opacity=op.kernel_x;
        out.color[0]=op.kernel_y;
        out.alpha=op.flags;
        return;
    }
    out.opacity=op.opacity;
    for (unsigned i=0;i<3;++i) {
        out.add[i]=op.add[i];
        out.color[i]=op.color[i];
    }
    out.use_alpha=op.use_alpha?1:0;
    out.color_key=op.color_key?1:0;
    out.additive=op.kind==EF_RENDER_OP_PICTURE ? (op.additive?1:0) : op.flags;
    out.alpha=op.alpha;
    if (!op.wipe_data.empty()) {
        out.wipe_data=op.wipe_data.data();
        out.wipe_len=static_cast<std::uint32_t>(op.wipe_data.size());
    }
    if (op.detail_texture) {
        const auto& r=op.detail_texture->content;
        out.detail_content={r.x,r.y,r.width,r.height};
        out.detail_rgba=op.detail_texture->pixels.rgba.data();
        out.detail_token=op.detail_token;
    }
}

template<class GpuFrame>
inline bool try_gpu_present_story(ANativeWindow* window,const GpuFrame& frame) noexcept {
    if (!window || !frame.eligible || !frame.scene || frame.scene->width==0 || frame.scene->height==0)
        return false;
    const std::size_t pixels=static_cast<std::size_t>(frame.scene->width)*frame.scene->height;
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
    if (frame.scene_gpu) {
        if (!frame.scene_ops && frame.scene_op_count) return false;
        try {
            std::vector<ef_render_layer_op> ops;
            ops.reserve(frame.scene_op_count);
            for (std::uint32_t i=0;i<frame.scene_op_count;++i) {
                ef_render_layer_op converted{};
                fill_render_layer_op(converted,frame.scene_ops[i]);
                // The final screen slot sees the dialogue, but never the floating controls.
                if (converted.kind==EF_RENDER_OP_MESSAGE) {
                    if (!plane) return false;
                    converted.texture_rgba=plane;
                    converted.texture_width=frame.scene->width;
                    converted.texture_height=frame.scene->height;
                    converted.texture_token=frame.plane_revision | (1ULL<<63U);
                    plane=nullptr;
                }
                ops.push_back(converted);
            }
            return ef_android_wgpu_present_story_ops_v2(window,frame.scene->width,frame.scene->height,
                ops.empty()?nullptr:ops.data(),static_cast<unsigned>(ops.size()),plane,
                plane?1U:0U,floating,
                static_cast<unsigned long long>(frame.plane_revision))!=0;
        } catch (...) {
            return false;
        }
    }
    if (frame.scene->rgb.size()<pixels*3) return false;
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

inline int gpu_backend() noexcept { return ef_android_wgpu_backend(); }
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
inline int gpu_backend() noexcept { return 0; }
inline void release_gpu_surface(ANativeWindow*) noexcept {}
#endif

// Owned and sampled by one game worker. The presenter is process-wide and
// also handles menus and other sessions, so its aggregate counts do not apply.
struct PresentationStats {
    enum class Path { Cpu, Scene, Story, Upload };
    int backend=0;
    std::uint64_t frames=0,scenes=0,stories=0,uploads=0,failed=0,pending=0,total_ns=0;

    void presented(Path path,std::uint64_t elapsed_ns) noexcept {
        backend=path==Path::Cpu ? 1 : gpu_backend();
        ++frames;
        total_ns+=elapsed_ns;
        switch (path) {
        case Path::Scene: ++scenes;break;
        case Path::Story: ++stories;break;
        case Path::Upload: ++uploads;break;
        case Path::Cpu: break;
        }
    }

    std::array<std::int32_t,8> snapshot(bool attached) const noexcept {
        const auto bounded=[](std::uint64_t value) {
            constexpr auto limit=std::numeric_limits<std::int32_t>::max();
            return value>static_cast<std::uint64_t>(limit) ? limit : static_cast<std::int32_t>(value);
        };
        return {attached?backend:0,bounded(frames),bounded(scenes),bounded(stories),bounded(uploads),
                bounded(failed),bounded(frames?total_ns/frames/1000:0),bounded(pending)};
    }
};

}
