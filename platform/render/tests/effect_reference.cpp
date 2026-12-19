// Reference input for gpu_effects_match_software. Link to emberfall-render
// and pass the resulting path as EMBERFALL_EFFECT_REFERENCE to cargo test.
// Records contain scalar fields, owned RGBA/lookup pixels and CPU RGB output.
// Neither C++ pointers nor implementation-dependent struct padding are written.
#include "../src/effects.hpp"
#define EF_GPU_PRESENTER 1
#include "../../android/player/gpu_present.hpp"

#include <cstdio>
#include <cstdlib>

#if defined(_WIN32)
#include <fcntl.h>
#include <io.h>
#endif

namespace {
using namespace emberfall::render;

void write_bytes(const void* data,std::size_t size) {
    if (size && std::fwrite(data,1,size,stdout)!=size) std::exit(2);
}
void word(std::int32_t value) { write_bytes(&value,sizeof(value)); }
void rect(ef_render_rect r) { word(r.x);word(r.y);word(r.width);word(r.height); }

std::shared_ptr<Texture> image(int w,int h,unsigned seed,bool alpha,bool crop=false) {
    auto texture=std::make_shared<Texture>();
    texture->canvas_width=w;texture->canvas_height=h;
    texture->content=crop?Rect{2,3,w-5,h-7}:Rect{0,0,w,h};
    auto& pixels=texture->pixels;
    pixels.width=static_cast<unsigned>(texture->content.width);
    pixels.height=static_cast<unsigned>(texture->content.height);
    texture->has_mask=alpha;
    for (unsigned i=0;i<pixels.width*pixels.height;++i) {
        const unsigned x=(i%37)?i:0;
        for (unsigned c=1;c<=3;++c) pixels.rgba.push_back(static_cast<Byte>(seed*c+x*137+(x*c>>2)));
        pixels.rgba.push_back(static_cast<Byte>(!alpha || i%7==1?255:i%7==0?0:i*53));
    }
    return texture;
}

void record(int id,const Surface& cpu,const GpuLayerOp* ops,std::size_t count) {
    word(id);word(static_cast<int>(cpu.width));word(static_cast<int>(cpu.height));word(static_cast<int>(count));
    for (std::size_t i=0;i<count;++i) {
        ef_render_layer_op op{};
        emberfall::android::fill_render_layer_op(op,ops[i]);
        word(op.kind);word(op.opacity);word(op.has_mask);word(op.use_alpha);word(op.color_key);word(op.additive);
        rect(op.content);rect(op.source);rect(op.destination);rect(op.detail_content);
        for (auto v:op.color) word(v);
        for (auto v:op.add) word(v);
        word(op.alpha);word(static_cast<std::int32_t>(op.wipe_len));
        write_bytes(op.wipe_data,static_cast<std::size_t>(op.wipe_len)*4);
        if (ops[i].texture) write_bytes(op.texture_rgba,ops[i].texture->pixels.rgba.size());
        if (ops[i].detail_texture) write_bytes(op.detail_rgba,ops[i].detail_texture->pixels.rgba.size());
    }
    write_bytes(cpu.rgb.data(),cpu.rgb.size());
}

void matrix(int w,int h,bool cropped) {
    const auto base=image(w,h,33,false),alpha=image(w,h,91,true,cropped),key=image(w,h,179,false,cropped);
    const auto second=image(w,h,149,true),mask=image(w,h,237,true);
    const Rect rect{0,0,w,h};
    Surface start{static_cast<unsigned>(w),static_cast<unsigned>(h),{}};
    for (std::size_t i=0;i<base->pixels.rgba.size();i+=4)
        for (std::size_t c=0;c<3;++c) start.rgb.push_back(base->pixels.rgba[i+c]);
    GpuLayerOp initial;
    initial.kind=GpuLayerOp::Picture;
    initial.texture=base;initial.content=rect;initial.source=rect;initial.destination=rect;
    initial.use_alpha=false;
    std::array<bool,141> covered{};
    const auto run=[&](int id,std::vector<std::int32_t> args={},bool no_mask=false){
        std::array<Layer,32> slots{};
        for (auto& l:slots) {
            l.from={-3,4,w,h};l.to={3,-4,w,h};l.source=rect;
            l.texture=second;
        }
        slots[13].texture=mask;
        auto& l=slots[4];
        l.enabled=true;l.effect=id;l.texture=no_mask?key:alpha;l.parameters=std::move(args);
        if (id==76) l.from=l.to=rect;
        effects::configure(l,4,w,h);
        for (int i=0;i<7;++i) {
            ++l.count;
            effects::advance(l,w,h);
        }
        const effects::AnimationTexture assets=[&](const std::string&){return second;};
        std::vector<GpuLayerOp> ops{initial};
        if (!effects::emit_gpu(ops,slots,4,w,h,false,assets,false,true,base)) {
            std::fprintf(stderr,"Missing GPU route for effect %d\n",id);std::exit(3);
        }
        auto cpu=start;
        effects::draw(cpu,slots,4,start,false,assets,false,true);
        record(id,cpu,ops.data(),ops.size());
        covered.at(static_cast<unsigned>(id))=true;
    };
    for (int id:{12,14,18,19,20,22,23,24,26,27,28,29,31,32,33,36,37,39,40,42,43,50,
                 55,56,57,60,62,63,64,68,70,72,78,79,84,87,88,89,90,94,95,96,98,
                 101,103,104,107,108,109,110,111,112,113,114,115,116,117,118,119,
                 120,121,123,124,127,128,129,130,131,132,133,137}) run(id);
    run(18,{20,1},true);
    run(19,{20,4,4,1,9,0,73,24});
    run(20,{17,-80,111,-34},true);
    run(36,{20,0,0,w/2,h/2});
    run(50,{18,70,-40,100,-20,90,40,0,0,-120,12,42,34,55,70,0,h});
    run(59,{20,0,12,0,0,100,0,0,1});
    run(60,{20,12,13,8,0,0,1,0,100});
    run(63,{20,9,7,1,-1,3,5,8,2,4,73,32});
    run(64,{18,145,5,0,0,130,80,2,63,90});
    run(90,{20,31,241,97,1,1});
    run(101,{20,12,13,0,0,0,1,1,100,0});
    run(103,{20,1,3,8,9,2,180,-50,40,2});
    run(120,{20,81,-21,73,99,3,-1,0,0,0,2,5,4,1});
    run(130,{20,0,0,255,435,-20,20,210,100,23,89,240,31,118,-5});
    run(131,{20,-195,-60});
    run(133,{20,7,8,0,6,7});
    for (int id:{48,67,74,80,86,91,92,93,97,102,106,139}) run(id);
    run(48,{20,0,9,17,0,0,1,70,30});
    run(13);
    for (int mode=0;mode<4;++mode) run(76,{20,mode,0,0,45,50});
    run(67,{20,30,10,35,90,2});
    run(92,{20,5,8,7,10,2,-1,-1},true);
    run(139,{20,8,7,0,0,0,w,h,1,3,2,11,16,1,1,70});
    for (int id:{15,51,69,71,81,82,83,85,138}) run(id);
    run(15,{7,1});
    run(51,{20,12,0,0,w/2,h/2,w/2,h/2,w,h,1});
    run(69,{20,12,27,8,120,18,9,3,1,2,2,3,80,1,2,1,0});
    run(71,{20,100,16,16,30,10,0,0,180,-220,210,0,0,0,50});
    run(81,{20,1,2,w/2,h/2,0,100,0,0,83,19});
    run(82,{20,h,1,107,11,10,1000,50,1,1,100,-80,70});
    run(83,{20,67,80,90,170,2,h-3,40,50,15,20,29,30,w/2});
    run(138,{20,85,10,8,1,1,30,85,w/2,h/2,18,15});
    run(75);
    run(105);
    run(105,{20,w/3,h/3,-270,0,0,0,65,72,0,0,120,90});
    run(140);
    for (int mode:{0,1,2}) for (int filter:{0,1})
        run(140,{20,mode,filter,47,3,2,3,110,50,42,160,71,93,0,0,0,0,0,0,0,0,31,-15,41,8,2,17});
    for (int square:{0,1}) {
        run(122,{20,4,3,w/2,h/2,0,0,100,0,5,3,28,20,square,20,9,-3,6,0,0,3,60});
        run(136,{20,6,8,25,19,square,89,75,0,0,1,0,0,110,210,50,4,60,13,72,56});
    }
    // The blur family is routed through Layers and uses separate shaders.
    for (const auto id:{77,125,126}) {
        Layers gpu(w,h),cpu(w,h);
        for (auto* scene:{&gpu,&cpu}) {
            scene->saved_screen(start,true);
            scene->bind(4,alpha,false);
            scene->effect(4,id,{20,6,5});
            scene->set_message_plane(nullptr);
        }
        const auto view=gpu.prepare_gpu_story();
        if (!view.scene_gpu) {std::fprintf(stderr,"Missing blur route for %d\n",id);std::exit(5);}
        record(id,cpu.surface(),view.scene_ops,view.scene_op_count);
        covered.at(static_cast<unsigned>(id))=true;
    }
    for (unsigned i=0;i<covered.size();++i) {
        if (effects::known(static_cast<int>(i)) && !covered[i]) {
            std::fprintf(stderr,"No GPU comparison case for effect %u\n",i);
            std::exit(6);
        }
    }
    // Saved background and post-message screen slot must preserve op order.
    for (const auto n:{16U,32U}) {
        Layers gpu(w,h,n),cpu(w,h,n);
        for (auto* scene:{&gpu,&cpu}) {
            scene->saved_screen(start,true);
            scene->bind(n-1,alpha,false);
            scene->effect(n-1,99,{20,8,11,9,12,15,11,1});
            scene->set_message_plane(nullptr);
        }
        const auto view=gpu.prepare_gpu_story();
        if (!view.scene_gpu) {std::fprintf(stderr,"Unaccelerated screen layer %u\n",n-1);std::exit(4);}
        record(1000+static_cast<int>(n),cpu.surface(),view.scene_ops,view.scene_op_count);
    }
}
} // namespace

int main() {
#if defined(_WIN32)
    if (_setmode(_fileno(stdout),_O_BINARY)==-1) return 1;
#endif
    matrix(97,67,false);
    matrix(52,39,true);
    return std::ferror(stdout)?2:0;
}
