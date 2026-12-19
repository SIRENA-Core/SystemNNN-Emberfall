// GPU submission is simulated at the Layers boundary. The actual shaders are
// compared with draw_wipe() separately in emberfall-gpu's wipe_tests.rs.
#include "emberfall/layers.hpp"
#include "../../../core/include/nnn/snapshot.hpp"
#include <cstdio>
#include <cstdlib>
#include <memory>
#include <string>

namespace {
using namespace emberfall::render;

void require(bool ok, const char* what) {
    if (!ok) {
        std::fprintf(stderr, "GPU wipe regression: %s\n", what);
        std::exit(1);
    }
}

constexpr int width=17, height=13;
constexpr unsigned duration=12;

struct Image {
    std::shared_ptr<Texture> texture=std::make_shared<Texture>();
    Surface frame{width,height,{}};

    explicit Image(unsigned seed) {
        texture->name="frame"+std::to_string(seed);
        texture->canvas_width=width;
        texture->canvas_height=height;
        texture->content={0,0,width,height};
        texture->pixels={width,height,{}};
        for (unsigned i=0;i<width*height;++i) {
            for (unsigned c=0;c<3;++c) {
                const auto b=static_cast<Byte>(seed+c*57+i*31);
                texture->pixels.rgba.push_back(b);
                frame.rgb.push_back(b);
            }
            texture->pixels.rgba.push_back(255);
        }
    }
};

const Image a(11), b(127), c(239);

Surface reference(const Surface& from,const Surface& to,int type,unsigned at,unsigned frames=duration) {
    Surface result=from;
    draw_wipe(result,from,to,type,at,frames);
    return result;
}

void check_endpoint(const GpuLayerOp& op,const Surface& expected) {
    require(op.texture && op.texture_token && !op.use_alpha,"missing opaque endpoint texture");
    const auto& image=op.texture->pixels;
    require(image.width==expected.width && image.height==expected.height &&
            image.rgba.size()==std::size_t{image.width}*image.height*4,"endpoint size");
    for (std::size_t i=0,j=0;i<image.rgba.size();i+=4,j+=3) {
        require(image.rgba[i]==expected.rgb[j] && image.rgba[i+1]==expected.rgb[j+1] &&
                image.rgba[i+2]==expected.rgb[j+2] && image.rgba[i+3]==255,"endpoint pixels");
    }
}

struct Tokens { std::uint64_t before,after; };
Tokens candidate(Layers& scene,const Surface& before,const Surface& after,int type,unsigned at) {
    const auto view=scene.prepare_gpu_story(true,true);
    require(view.eligible && view.scene_gpu && view.scene_ops && !view.plane,"wipe must route without a UI plane");
    require(view.scene_op_count==(at ? 2u : 1u),"frame zero must submit only the outgoing image");
    const auto& start=view.scene_ops[0];
    require(start.kind==GpuLayerOp::Picture,"first operation must draw the outgoing image");
    check_endpoint(start,before);
    if (!at) return {start.texture_token,0};
    const auto& end=view.scene_ops[1];
    require(end.kind==GpuLayerOp::Wipe && end.color[0]==type &&
            end.color[1]==static_cast<int>(at) && end.color[2]==static_cast<int>(duration),"wipe clock");
    check_endpoint(end,after);
    require(end.texture_token!=start.texture_token,"different endpoints share a token");
    if (type==34 || type==35) require(end.wipe_data.size()>=height,"missing shard row heads");
    return {start.texture_token,end.texture_token};
}

void start(Layers& scene,int type,const Layers::OverlapDecoration& decorate={}) {
    scene.bind(0,a.texture,false);
    scene.after_present();
    scene.prepare_overlap();
    scene.bind(0,b.texture,false);
    require(scene.start_overlap(duration,type,decorate),"supported transition rejected");
}

void route_all_types() {
    for (int type=0;type<=95;++type) {
        Layers scene(width,height);
        start(scene,type);
        const auto first=candidate(scene,a.frame,b.frame,type,0);
        scene.after_present_gpu();
        scene.advance(3);
        const auto early=candidate(scene,a.frame,b.frame,type,3);
        require(first.before==early.before,"outgoing texture reuploaded between frames");
        scene.after_present_gpu();
        scene.advance(4);
        const auto late=candidate(scene,a.frame,b.frame,type,7);
        require(early.before==late.before && early.after==late.after,"endpoint token churn");
        // A candidate, even if drawn for inspection, is not a committed frame.
        require(scene.presented_surface().rgb==reference(a.frame,b.frame,type,3).rgb,"uncommitted frame replaced the outgoing frame");
        require(scene.surface().rgb==reference(a.frame,b.frame,type,7).rgb,"failed GPU submit must redraw same step on CPU");
        require(scene.presented_surface().rgb==reference(a.frame,b.frame,type,3).rgb,"unsubmitted CPU fallback overwrote the prior frame");
        scene.after_present();
        require(scene.presented_surface().rgb==reference(a.frame,b.frame,type,7).rgb,"CPU fallback not committed");
        scene.advance(2);
        candidate(scene,a.frame,b.frame,type,9);
        scene.after_present_gpu();
        scene.advance(3);
        require(!scene.overlapping() && scene.needs_redraw(),"last frame was not scheduled");
        require(scene.presented_surface().rgb==reference(a.frame,b.frame,type,9).rgb,"unpresented endpoint became visible early");
        require(scene.surface().rgb==b.frame.rgb,"wrong plain endpoint");
        scene.after_present();
        require(scene.presented_surface().rgb==b.frame.rgb,"plain endpoint did not commit");
    }
}

void consecutive(unsigned slots) {
    Layers scene(width,height,slots);
    scene.bind(0,a.texture,false);
    auto plane=std::make_shared<MessagePlane>();
    plane->width=width;
    plane->height=height;
    plane->stride=4*width;
    plane->rgba=c.texture->pixels.rgba;
    plane->floating_rgba=b.texture->pixels.rgba;
    scene.set_message_plane(plane);
    const auto view=scene.prepare_gpu_story();
    require(view.eligible && view.scene_gpu && view.plane==plane.get(),"initial dialogue submission");
    scene.after_present_gpu();
    scene.clear_message_plane();
    scene.bind(0,b.texture,false);
    scene.prepare_overlap([](Surface& frame){frame.rgb.clear();return false;});
    require(scene.start_overlap(duration,0),"first wipe");
    // The clean frame contains the dialogue but not the floating UI.
    candidate(scene,c.frame,b.frame,0,0);
    scene.after_present_gpu();
    scene.advance(5);
    const auto first=candidate(scene,c.frame,b.frame,0,5);
    scene.after_present_gpu();
    scene.advance(2);
    candidate(scene,c.frame,b.frame,0,7); // failed submission, then skip the rest
    scene.finish_overlap();
    const auto committed=reference(c.frame,b.frame,0,5);
    scene.bind(0,a.texture,false);
    scene.prepare_overlap();
    require(scene.start_overlap(duration,34),"second wipe");
    candidate(scene,committed,a.frame,34,0);
    scene.after_present_gpu();
    scene.advance(1);
    const auto second=candidate(scene,committed,a.frame,34,1);
    require(first.before!=second.before && first.after!=second.after,"consecutive wipes reused stale textures");
    scene.after_present_gpu();
    require(scene.presented_surface().rgb==reference(committed,a.frame,34,1).rgb,"second wipe sampled the wrong source");
}

void snapshot(bool decorated) {
    const int type=35;
    Layers scene(width,height),restored(width,height);
    Layers::OverlapDecoration overlay;
    if (decorated) overlay=[](Surface& target){target=c.frame;};
    const auto& endpoint=decorated ? c.frame : b.frame;
    start(scene,type,overlay);
    scene.advance(4);
    candidate(scene,a.frame,endpoint,type,4);
    scene.after_present_gpu();
    nnn::snapshot::Writer writer;
    scene.save_snapshot(writer,decorated);
    nnn::snapshot::Reader inspect(writer.bytes);
    require(Layers::inspect_snapshot(inspect,true,true,true,true,true,decorated)==duration-4 &&
            inspect.remaining()==0,"snapshot inspection lost the wipe clock");

    // Overwrite a different in-flight transition, including any cached textures.
    start(restored,9,[](Surface& target){target=a.frame;});
    restored.advance(2);
    candidate(restored,a.frame,a.frame,9,2);
    restored.after_present_gpu();
    nnn::snapshot::Reader reader(writer.bytes);
    restored.load_snapshot(reader,[](const std::string& name) {
        return name==b.texture->name ? b.texture : std::shared_ptr<Texture>{};
    },true,true,true,true,true,decorated);
    require(reader.remaining()==0 && restored.presented_surface().rgb.empty(),"restore inherited stale presentation");
    require(restored.overlap_type()==type && restored.overlap_remaining()==duration-4,"restore changed the transition");
    candidate(restored,a.frame,endpoint,type,4);
    restored.after_present_gpu();
    require(restored.presented_surface().rgb==reference(a.frame,endpoint,type,4).rgb,"restored frame mismatch");
    restored.advance(duration-4);
    require(restored.surface().rgb==endpoint.rgb,"restored transition finished on the wrong endpoint");
    restored.after_present();
    restored.resume_overlap_scene();
    require(restored.surface().rgb==b.frame.rgb,"decoration leaked into the script scene");
    restored.prepare_overlap();
    restored.bind(0,a.texture,false);
    require(restored.start_overlap(duration,0),"follow-up transition");
    candidate(restored,endpoint,a.frame,0,0);
}

void fallback() {
    Layers scene(width,height);
    start(scene,0);
    scene.advance(6);
    require(!scene.prepare_gpu_story(false,true).eligible,"disabled scene GPU must not route wipes");
    require(!scene.prepare_gpu_story(true,false).eligible,"missing plain submission permission");
    require(scene.surface().rgb==reference(a.frame,b.frame,0,6).rgb,"disabled GPU changed CPU output");
    scene.after_present();
    scene.finish_overlap();
    scene.prepare_overlap();
    scene.bind(0,c.texture,false);
    require(scene.start_overlap(70000,0),"long wipe on CPU");
    scene.advance(35000);
    require(!scene.prepare_gpu_story(true,true).eligible,"oversize clock must take software path");
    const auto before=reference(a.frame,b.frame,0,6);
    require(scene.scene_surface().rgb==reference(before,c.frame,0,35000,70000).rgb,"long wipe CPU output");
    scene.finish_overlap();
    scene.prepare_overlap();
    scene.bind(0,a.texture,false);
    require(scene.start_overlap(0,22) && !scene.overlapping() && scene.surface().rgb==a.frame.rgb,
            "instant transition endpoint");
}
} // namespace

int main() {
    route_all_types();
    for (const unsigned count : {16u,32u}) consecutive(count);
    snapshot(false);
    snapshot(true);
    fallback();
}
