// Standalone CPU oracle for gpu_wipes_match_software in the Rust GPU tests.
// Build with platform/render/src/wipes.cpp, -std=c++17 and the render includes.
// Usage: wipe_reference width height frame frames > records.bin
#include "../src/wipes.hpp"

#include <array>
#include <charconv>
#include <cstdio>
#include <cstring>
#include <system_error>

#if defined(_WIN32)
#include <fcntl.h>
#include <io.h>
#endif

namespace {
using namespace emberfall::render;

bool write_bytes(const void* data, std::size_t count) {
    return count == 0 || std::fwrite(data, 1, count, stdout) == count;
}

bool write_image(Surface& image, unsigned seed) {
    // The top-left key recurs inside the picture so that transparent zooms
    // exercise both the transparent and the blended paths.
    std::vector<Byte> rgba;
    rgba.reserve(static_cast<std::size_t>(image.width) * image.height * 4);
    for (std::uint32_t y = 0; y < image.height; ++y) {
        for (std::uint32_t x = 0; x < image.width; ++x) {
            const unsigned n = (x + 5 * y) % 23 == 0 ? 0 : x * 347 + y * 971;
            for (unsigned c = 0; c < 3; ++c) {
                const auto b = static_cast<Byte>(seed + c * 131 + (n * (9 + 2 * c) >> c));
                image.rgb.push_back(b);
                rgba.push_back(b);
            }
            rgba.push_back(255);
        }
    }
    return write_bytes(rgba.data(), rgba.size());
}
} // namespace

int main(int argc, char** argv) {
    if (argc != 5) return 2;
    std::array<std::uint32_t,4> spec{};
    for (std::size_t i = 0; i < spec.size(); ++i) {
        const auto* begin = argv[i + 1];
        const auto* end = begin + std::strlen(begin);
        const auto result = std::from_chars(begin, end, spec[i]);
        if (result.ec != std::errc{} || result.ptr != end) return 2;
    }
    const auto [w, h, frame, frames] = spec;
    std::vector<std::int32_t> geometry;
    if (!prepare_wipe_data(geometry, w, h, 0, frame, frames)) return 2;
#if defined(_WIN32)
    if (_setmode(_fileno(stdout), _O_BINARY) == -1) return 1;
#endif
    Surface before{w,h,{}}, after{w,h,{}};
    if (!write_image(before, 13) || !write_image(after, 218)) return 1;

    // Images in RGBA8, then for each type: native-endian i32 word count,
    // scanline words and the tightly packed RGB8 result from the CPU renderer.
    auto output = before;
    for (int type = 0; type <= 95; ++type) {
        draw_wipe(output, before, after, type, frame, frames);
        if (!prepare_wipe_data(geometry, w, h, type, frame, frames)) return 3;
        const auto count = static_cast<std::uint32_t>(geometry.size());
        if (!write_bytes(&count, sizeof count) ||
            !write_bytes(geometry.data(), geometry.size() * sizeof(std::int32_t)) ||
            !write_bytes(output.rgb.data(), output.rgb.size())) return 1;
    }
    return 0;
}
