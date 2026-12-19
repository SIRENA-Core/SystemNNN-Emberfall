#pragma once

#include "emberfall/render.hpp"
#include <array>
#include <cstddef>
#include <functional>
#include <memory>
#include <string>
#include <unordered_map>
#include <utility>

namespace nnn::snapshot { class Writer; class Reader; }

namespace emberfall::render {

namespace effects { struct State; }

// Pixel storage holds only the visible DWQ region. Script rectangles use the original canvas.
struct Texture {
    std::string name, source;
    int canvas_width = 0, canvas_height = 0;
    Rect content{};
    RgbaImage pixels;
    bool has_mask = true;
    // A stable resource key can distinguish the same basename in different packs.
    static constexpr std::size_t max_asset_id_bytes = 1024;
    std::string asset_id;
};

// Phase 4 GPU layer op (mirrors ef_render_layer_op in
// platform/ffi/emberfall_render_backend.h). One op is one full-canvas pass
// applied in order on top of the previous scene texture.
struct GpuLayerOp {
    enum Kind : std::int32_t {
        Picture = 1, Tint = 2, Blur = 3, BlurMask = 4, Wipe = 5, Effect = 6,
        Message = 7, Backdrop = 8
    };
    std::int32_t kind = 0;
    // Picture: crop pixels stay alive while the op vector is cached.
    std::shared_ptr<const Texture> texture;
    std::uint64_t texture_token = 0;
    Rect content{}, source{}, destination{};
    std::int32_t opacity = 100;
    std::array<std::int32_t,3> add{};
    bool use_alpha = true, color_key = false, additive = false;
    // Tint.
    std::array<std::int32_t,3> color{};
    std::int32_t alpha = 0;
    // Blur / BlurMask (Phase 8 blur family).
    std::int32_t kernel_x = 0, kernel_y = 0, flags = 0;
    // Optional effect data. Pointers passed to the renderer only borrow these
    // buffers for the synchronous submission.
    std::shared_ptr<const Texture> detail_texture;
    std::uint64_t detail_token = 0;
    std::vector<std::int32_t> wipe_data;
};

void paint_texture(Surface& out,const Texture& texture,Rect source,Point origin,int opacity=100);
enum class PictureBlend { Standard, PcColorAdd, PcTranslucent };
struct PictureStyle {
    int opacity=100;
    std::array<int,3> add{};
    bool alpha=true,color_key=false,additive=false;
    PictureBlend blend=PictureBlend::Standard;
};
// CPicture's masked/color-add/additive asset operations share the layer painter.
void paint_texture(Surface& out,const Texture& texture,Rect source,Point origin,const PictureStyle& style);
void paint_rectangle(Surface& out,Rect bounds,std::array<int,3> color,int opacity);

struct Layer {
    std::shared_ptr<const Texture> texture;
    Rect source{}, from{}, to{};
    std::vector<std::int32_t> parameters;
    std::shared_ptr<effects::State> effect_state;
    std::uint32_t count = 0;
    int effect = 0;
    bool enabled = false;
    bool opaque = false;
};
struct FragmentMesh {
    std::vector<std::array<int,2>> vertices;
    std::vector<std::vector<int>> faces;
};

struct ChartLayerTarget {
    Byte* pixels=nullptr;
    std::size_t stride=0,size=0;
};
struct ChartLayerSource {
    const Byte* pixels=nullptr;
    std::size_t stride=0,size=0;
    bool opaque=false;
};
struct ChartLayerScratch {
    Surface frame;
};

// Logical-resolution premultiplied RGBA8 UI plane for single-pass Story composition
// (Layers 0..N-2 -> optional C++ LPrintBG backdrop -> MessagePlane -> Layer Slot N-1).
struct MessagePlane {
    unsigned width=0,height=0;
    std::size_t stride=0;
    std::vector<Byte> rgba;
    // CTaihi-style decorations, presented after the screen effect and never
    // included in EFFECT_GET, PREPAREOVERRAP, or a save thumbnail.
    std::vector<Byte> floating_rgba;
    bool show_backdrop=true;
};

// A detached frame for a host that draws its message UI between the scene and
// the last script layer. The host supplies a premultiplied RGBA message plane.
class ScreenLayerFrame {
public:
    unsigned width() const noexcept { return scene_.width; }
    unsigned height() const noexcept { return scene_.height; }
    bool captures_screen() const noexcept;
    const Surface& composed() const noexcept { return output_; }
    Surface capture_without_ui() const;
    void composite(Byte* pixels,std::size_t stride,bool show_backdrop=true);

private:
    friend class Layers;
    Surface scene_,decorated_scene_,saved_,output_;
    std::array<Layer,32> slots_;
    std::vector<std::pair<std::string,std::shared_ptr<const Texture>>> animation_;
    unsigned screen_slot_=31;
    bool animation_off_=false,speaking_=false,draw_last_=true;
};

class Layers {
public:
    using TextureReader=std::function<std::shared_ptr<const Texture>(const std::string&)>;
    using OverlapDecoration=std::function<void(Surface&)>;
    // The message background owns which parts remain visible when the user hides the UI.
    using MessageDecoration=std::function<void(Surface&,bool)>;
    // Decorate the outgoing RGB frame. Return false without changing it when no host frame is available.
    using OverlapCapture=std::function<bool(Surface&)>;
    Layers(int width,int height,unsigned layer_count=32);
    void clear_all();
    void clear(unsigned slot);
    void bind(unsigned slot, std::shared_ptr<const Texture> texture, bool preload);
    void rectangle(unsigned slot, Rect from, Rect to);
    // Unknown effects still draw their texture and return false for reporting.
    bool effect(unsigned slot, int number, std::vector<std::int32_t> parameters,const FragmentMesh* mesh=nullptr);
    bool restore_layer(unsigned slot,Layer layer,const FragmentMesh* mesh=nullptr);
    void advance(std::uint32_t frames,Point cursor={-1,-1});
    void prepare_overlap(const OverlapCapture& capture={});
    bool start_overlap(std::uint32_t frames,int type=0,const OverlapDecoration& decorate={},
                       const OverlapCapture& capture={});
    void finish_overlap();
    void resume_overlap_scene();
    bool has_overlap_decoration() const noexcept { return !overlap_display_.rgb.empty(); }
    bool overlapping() const noexcept;
    std::uint32_t overlap_remaining() const noexcept { return overlap_time_-overlap_count_; }
    int overlap_type() const noexcept { return overlap_type_; }
    unsigned width() const noexcept { return output_.width; }
    unsigned height() const noexcept { return output_.height; }
    unsigned layer_count() const noexcept { return screen_slot_+1; }
    const Surface& surface();
    const Surface& scene_surface();
    // The scene-only counterpart of the just-composed story frame.
    const Surface& composed_scene() const noexcept { return output_; }
    void set_message_plane(std::shared_ptr<const MessagePlane> plane,MessageDecoration backdrop={},
                           bool draw_screen_slot=true,std::vector<GpuLayerOp> backdrop_ops={});
    void clear_message_plane() noexcept;
    bool message_plane_active() const noexcept { return message_plane_active_; }
    void after_present();
    void set_presented_solid(Byte r,Byte g,Byte b);
    void clear_presented() noexcept {
        if (presented_gpu_pending_) materialize_gpu_pending();
        presented_={}; presented_gpu_pending_=false; gpu_pending_plane_.reset();
        gpu_story_base_=false; gpu_scene_unbuilt_=false; gpu_pending_scene_.reset(); gpu_staged_scene_.reset(); gpu_wipe_pending_=false;
    }
    const Surface& presented_surface() const noexcept {
        if (presented_gpu_pending_) const_cast<Layers*>(this)->materialize_gpu_pending();
        return presented_;
    }
    // A candidate is committed only by after_present_gpu(). A failed submit
    // must leave the prior clean frame available to captures and transitions.
    struct GpuStoryView {
        const Surface* scene=nullptr;
        const MessagePlane* plane=nullptr;
        std::uint64_t plane_revision=0;
        const GpuLayerOp* scene_ops=nullptr;
        std::uint32_t scene_op_count=0;
        bool scene_gpu=false;
        bool eligible=false;
    };
    GpuStoryView prepare_gpu_story(bool allow_scene_gpu=true,bool allow_plain=false);
    // Equivalent to after_present() without calling surface(): the presented
    // clean frame is materialized lazily when queried.
    void after_present_gpu(bool keep_scene=false);
    // A scene-only mini-CG is requested by a subset of games. Materialize
    // it lazily on save, and never include the message or floating controls.
    const Surface& presented_scene() noexcept {
        if (presented_gpu_pending_) materialize_gpu_pending();
        return presented_scene_;
    }
    bool has_last_decorated_endpoint() const noexcept { return !last_decorated_endpoint_.rgb.empty(); }
    bool screen_layer_active() const noexcept;
    void capture_screen_layer(bool enable,OverlapDecoration backdrop={});
    std::unique_ptr<ScreenLayerFrame> take_screen_layer() noexcept { return std::move(screen_layer_); }
    void commit_screen_capture(Surface frame);
    // SELECTCHART interleaves three script layer groups with its own art.
    // Active targets are premultiplied RGBA8 at the supplied raster size,
    // or at logical size when omitted. Empty groups leave targets untouched.
    unsigned chart_layer_mask(unsigned center) const noexcept;
    unsigned draw_chart_layers(unsigned center,const std::array<ChartLayerTarget,3>& targets,ChartLayerScratch& scratch,
                               unsigned raster_width=0,unsigned raster_height=0);
    bool chart_needs_composite(unsigned center) const noexcept;
    // Read opaque tiles, then insert the two premultiplied panes between
    // script ranges. A missing center or content pane is transparent.
    bool draw_chart_composite(unsigned center,ChartLayerSource base,ChartLayerSource center_plane,
                              ChartLayerSource content,ChartLayerTarget target,ChartLayerScratch& scratch,
                              unsigned raster_width=0,unsigned raster_height=0);
    std::uint64_t composition_revision() const noexcept { return revision_; }
    void saved_screen(Surface frame,bool background=false);
    bool needs_redraw() const noexcept { return dirty_ || story_dirty_ || output_changed_; }
    void hide_layers(std::uint32_t mask) noexcept { hidden_=mask; invalidate(); }
    void animation_textures(TextureReader reader) { animation_textures_=std::move(reader); ++revision_; }
    void set_animation_off(bool off) noexcept { animation_off_=off; invalidate(); }
    void set_speaking(bool value) noexcept;
    std::uint32_t hidden_layers() const noexcept { return hidden_; }
    const std::array<Layer,32>& slots() const noexcept { return slots_; }
    unsigned duration(unsigned slot) const;
    Rect destination(unsigned slot) const;
    std::vector<std::int32_t> save_parameters(unsigned slot) const;
    void save_snapshot(nnn::snapshot::Writer& out,bool decorated_overlap=false) const;
    void load_snapshot(nnn::snapshot::Reader& in,const std::function<std::shared_ptr<const Texture>(const std::string&)>& texture,
                       bool compact_output=true,bool typed_overlap=true,bool opacity_field=true,bool once_state=true,
                       bool particle_state=true,bool decorated_overlap=false);
    static unsigned inspect_snapshot(nnn::snapshot::Reader& in,bool compact_output,bool typed_overlap,
                                     bool opacity_field,bool once_state,bool particle_state,bool decorated_overlap);

private:
    Layers()=default;
    std::array<Layer,32> slots_;
    TextureReader animation_textures_;
    Surface output_, previous_, target_, saved_, overlap_display_, last_decorated_endpoint_;
    Surface scene_base_, story_output_, presented_;
    std::shared_ptr<const MessagePlane> message_plane_;
    MessageDecoration message_backdrop_;
    std::vector<GpuLayerOp> backdrop_ops_;
    std::shared_ptr<const Texture> saved_texture_,wipe_before_,wipe_after_;
    std::uint32_t overlap_time_ = 0, overlap_count_ = 0;
    int overlap_type_=0;
    unsigned screen_slot_=31;
    std::uint32_t hidden_ = 0;
    std::uint64_t revision_=0;
    bool dirty_ = true;
    bool story_dirty_ = false;
    bool message_plane_active_ = false;
    bool message_draw_screen_slot_ = true;
    bool slot_last_once_before_ = false;
    bool has_rendered_ = false;
    bool saved_background_ = false;
    bool animation_off_ = false, speaking_ = false;
    bool capture_screen_layer_ = false;
    OverlapDecoration screen_backdrop_;
    std::unique_ptr<ScreenLayerFrame> screen_layer_;
    // A completed overlap already owns its endpoint pixels, but the platform
    // must still present them even when no layer needs to be recomposed.
    bool output_changed_ = false;
    // A GPU-prepared story frame keeps story_output_ at the scene+backdrop
    // base so the plane blend (and thus the CPU clean frame) is deferred
    // until a caller actually needs the presented pixels.
    bool gpu_story_base_ = false;
    // Phase 4: the current scene was prepared as GPU ops, so output_,
    // scene_base_ and story_output_ are stale until the CPU bitmap is rebuilt
    // on demand (materialize_gpu_pending / surface / scene_surface / snapshot).
    bool gpu_scene_unbuilt_ = false;
    bool presented_gpu_pending_ = false;
    std::shared_ptr<const MessagePlane> gpu_pending_plane_;
    std::vector<GpuLayerOp> gpu_wipe_ops_;
    struct GpuScene {
        std::vector<GpuLayerOp> ops;
        std::array<Layer,32> slots;
        std::uint32_t hidden = 0;
        bool animation_off = false, speaking = false, draw_last = false, captures = false;
        bool has_text = false, base_ready = false;
        MessageDecoration backdrop;
    };
    std::shared_ptr<GpuScene> gpu_pending_scene_,gpu_staged_scene_;
    Surface presented_scene_;
    bool keep_presented_scene_=false;
    bool gpu_staged_wipe_=false, gpu_wipe_pending_=false;
    std::uint32_t gpu_wipe_count_=0;
    std::unordered_map<const Texture*,std::pair<std::weak_ptr<const Texture>,std::uint64_t>> gpu_texture_tokens_;
    std::uint64_t message_revision_ = 0;
    void invalidate() noexcept { dirty_=true; ++revision_; }
    void compose(Surface& out,const OverlapDecoration& decorate={});
    void compose_story(bool rebuild_scene);
    void prepare_story_base(bool rebuild_scene);
    void rebuild_story_base(const GpuScene* snapshot=nullptr);
    bool emit_gpu_scene_ops(std::vector<GpuLayerOp>& ops,bool& captures);
    bool bind_gpu_textures(std::vector<GpuLayerOp>& ops);
    bool emit_gpu_wipe(std::vector<GpuLayerOp>& ops);
    void draw_gpu_snapshot(GpuScene& scene,const MessagePlane* plane);
    std::uint64_t gpu_texture_token(const std::shared_ptr<const Texture>& texture);
    void materialize_gpu_pending() noexcept;
    void finalize_gpu_story_base();
};
} // namespace emberfall::render
