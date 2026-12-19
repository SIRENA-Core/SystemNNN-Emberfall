#pragma once

#include "gpu_present.hpp"
#include <array>
#include <atomic>
#include <cstdint>
#include <mutex>
#include <utility>

struct ANativeWindow;

namespace emberfall::android {
// The UI and game session own separate references. Only window operations
// share this lock, so destroying a Surface need not wait for the VM.
class SurfaceBinding {
public:
    using Release=void (*)(ANativeWindow*);

    SurfaceBinding(ANativeWindow* window,Release release) : window_(window),release_(release),live_(window!=nullptr) {}
    ~SurfaceBinding() {
        if (window_) {
            release_gpu_surface(window_);
            release_(window_);
        }
    }

    bool available() const { return live_.load(std::memory_order_acquire); }
    void deactivate() noexcept { live_.store(false,std::memory_order_release); }

    template<class Draw>
    void submit(Draw&& draw) {
        std::lock_guard lock(mutex_);
        if (available()) draw(window_);
    }

    void invalidate() {
        deactivate();
        ANativeWindow* old;
        {
            std::lock_guard lock(mutex_);
            old=std::exchange(window_,nullptr);
        }
        // The presenter must drop its wgpu Surface while the ANativeWindow is
        // still alive, so notify it before the window reference is released.
        if (old) {
            release_gpu_surface(old);
            release_(old);
        }
    }

private:
    std::mutex mutex_;
    ANativeWindow* window_;
    Release release_;
    std::atomic_bool live_;
};

// AUTO, skip and choice gates may only inspect the first six fields. Mask
// them too while a replacement surface has not accepted a frame. The
// compositor still owns its pending DRAW and the previous clean image.
inline std::array<std::int32_t,8> presented_plane_key(
        const SurfaceBinding* surface,std::uint64_t posted_at,
        const std::array<std::int32_t,6>& key) noexcept {
    if (!surface || !surface->available() || !posted_at) return {};
    return {key[0],key[1],key[2],key[3],key[4],key[5],
            static_cast<std::int32_t>(posted_at),static_cast<std::int32_t>(posted_at>>32)};
}
}
