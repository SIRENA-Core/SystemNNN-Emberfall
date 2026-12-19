#pragma once

#include "effects.hpp"

#include <algorithm>

namespace emberfall::render::effects {
namespace {

// Bounds for packed coordinates and fixed-point products used by effects.wgsl.
inline bool gpu_coord(std::int64_t x) { return x>=-32768 && x<=32767; }
inline bool gpu_rect(Rect r) {
    return gpu_coord(r.x) && gpu_coord(r.y) && gpu_coord(r.width) && gpu_coord(r.height);
}
using GpuColor=std::array<int,3>;
inline GpuColor clamp_color(GpuColor rgb,int low=0) {
    for (auto& v:rgb) v=std::clamp(v,low,255);
    return rgb;
}

// Small lookup tables use ordinary RGBA8 texels. The wire representation is
// explicitly little-endian, independent of the host's byte order.
struct Table {
    explicit Table(unsigned w,unsigned h):image(std::make_shared<Texture>()) {
        image->canvas_width=static_cast<int>(w);
        image->canvas_height=static_cast<int>(h);
        image->content={0,0,static_cast<int>(w),static_cast<int>(h)};
        image->pixels.width=w;
        image->pixels.height=h;
        image->pixels.rgba.resize(static_cast<std::size_t>(w)*h*4);
    }
    void word(std::size_t n,std::uint32_t value) const {
        auto* p=image->pixels.rgba.data()+4*n;
        for (unsigned k=0;k<4;++k) p[k]=static_cast<Byte>(value>>(8U*k));
    }
    void pair(std::size_t n,int x,int y) const {
        word(n,static_cast<std::uint16_t>(x)|(static_cast<std::uint32_t>(y)<<16U));
    }
    std::shared_ptr<Texture> image;
};

// A drawing target for the same interpolation, spritesheet selection and
// animation routines as Surface. No pixel rendering or effect advancement.
struct GpuCanvas {
    unsigned width,height;
    const std::array<Layer,32>& layers;
    std::vector<GpuLayerOp>& ops;
    bool ok=true;
    std::shared_ptr<const Texture> external{};
    std::shared_ptr<const Texture> previous{};

    std::shared_ptr<const Texture> acquire(const Texture& t) {
        if (external.get()==&t) return external;
        if (previous.get()==&t) return previous;
        for (const auto& l:layers) if (l.texture.get()==&t) return l.texture;
        ok=false;
        return {};
    }
    GpuLayerOp& effect(int flags) {
        auto& op=ops.emplace_back();
        op.kind=GpuLayerOp::Effect;
        op.flags=flags;
        return op;
    }
    bool visible(Rect d) const {
        return d.width>0 && d.height>0 && d.x<static_cast<int>(width) && d.y<static_cast<int>(height) &&
               static_cast<std::int64_t>(d.x)+d.width>0 && static_cast<std::int64_t>(d.y)+d.height>0;
    }
    GpuLayerOp& image(int flags,const Texture& t,Rect src,Rect dst) {
        auto& op=effect(flags);
        op.texture=acquire(t);
        op.content=t.content;
        op.source=src;
        op.destination=dst;
        if (!gpu_rect(src) || !gpu_rect(dst) || !gpu_rect(t.content)) ok=false;
        return op;
    }
    void picture(const Texture& t,Rect src,Rect dst,int percent,GpuColor add,bool alpha) {
        if (percent<=0 || src.width<=0 || src.height<=0 || !visible(dst)) return;
        auto& op=image(0,t,src,dst);
        op.kind=GpuLayerOp::Picture;
        op.use_alpha=alpha;
        op.opacity=std::min(100,percent);
        op.add=clamp_color(add,-255);
    }
};

// Trigonometry stays in the game math (double precision). Most effects
// only need two signed 16-bit values per row in the fragment shader.
struct NoTable {};
NoTable effect_rows(Surface&,int,const std::shared_ptr<const Texture>&,unsigned=1) {return {};}
Table effect_rows(GpuCanvas& out,int id,const std::shared_ptr<const Texture>& texture,unsigned cols=1) {
    Table rows(cols,out.height);
    auto& op=out.effect(id);
    op.texture=texture;
    if (texture) {
        op.content=texture->content;
        if (!gpu_rect(op.content)) out.ok=false;
    }
    op.detail_texture=rows.image;
    return rows;
}
NoTable plane_rows(Surface&,int,const Texture&) {return {};}
Table plane_rows(GpuCanvas& out,int id,const Texture& texture) {
    return effect_rows(out,id,out.acquire(texture));
}

// Geometry that may overlap has to preserve insertion order. A compact row
// directory points at half-open spans. The last two lanes are effect-specific.
struct RowCommands {
    explicit RowCommands(unsigned height):rows(height) {}
    void append(std::int64_t y,std::int64_t first,std::int64_t last,int a,int b) {
        if (first>=last || y<0 || static_cast<std::size_t>(y)>=rows.size() || !ok) return;
        auto& row=rows[static_cast<std::size_t>(y)];
        if (row.size()>=256 || ++count>500000 || !gpu_coord(first) || !gpu_coord(last) ||
            !gpu_coord(a) || !gpu_coord(b)) {ok=false;return;}
        row.push_back({static_cast<int>(first),static_cast<int>(last),a,b});
    }
    void emit(GpuCanvas& out,int id,const std::shared_ptr<const Texture>& t={},GpuColor color={},int alpha=0) {
        if (!ok || (t && !gpu_rect(t->content))) {out.ok=false;return;}
        if (!count) return;
        auto at=rows.size()*2;
        Table table(256,static_cast<unsigned>((at+count*2+255)/256));
        for (std::size_t y=0;y<rows.size();++y) {
            table.word(y*2,static_cast<std::uint32_t>(at));
            table.word(y*2+1,static_cast<std::uint32_t>(rows[y].size()));
            for (const auto& span:rows[y]) {
                table.pair(at++,span[0],span[1]);
                table.pair(at++,span[2],span[3]);
            }
        }
        auto& op=out.effect(id);
        op.texture=t;
        if (t) op.content=t->content;
        op.detail_texture=table.image;
        op.alpha=alpha;op.color=color;
    }
    std::vector<std::vector<std::array<int,4>>> rows;
    std::size_t count=0;
    bool ok=true;
};
NoTable effect_spans(Surface&) {return {};}
RowCommands effect_spans(GpuCanvas& out) {return RowCommands(out.height);}

// Emit many small sprites as a *single* pass. Each tile points to an ordered
// list of sprites that intersect it. The original animation order is significant
// for the PC's truncating alpha arithmetic.
bool batch_sprites(GpuCanvas& out,std::size_t begin) {
    const auto end=out.ops.size();
    if (end-begin<=2) return true;
    if (!out.ok || end-begin>10000) return false;
    const auto texture=out.ops[begin].texture;
    if (!texture) return false;
    constexpr unsigned tile=32,table_width=256;
    const unsigned cols=(out.width+tile-1)/tile,rows=(out.height+tile-1)/tile;
    std::vector<std::vector<std::uint32_t>> lists(cols*rows);
    std::size_t words=lists.size()*2;
    for (std::size_t i=begin;i<end;++i) {
        const auto& op=out.ops[i];
        const auto& d=op.destination;
        if (op.texture!=texture || !gpu_rect(d) || !gpu_rect(op.source) ||
            (op.kind==GpuLayerOp::Picture && (!op.use_alpha || op.source.width!=d.width ||
             op.source.height!=d.height || op.opacity!=100)) ||
            (op.kind==GpuLayerOp::Effect && op.flags!=1 && op.flags!=2 && op.flags!=42 &&
             op.flags!=71 && op.flags!=131 &&
             !(op.flags==4 && op.detail_texture==texture))) return false;
        const auto x2=static_cast<unsigned>(std::clamp(d.x+d.width,0,static_cast<int>(out.width)));
        const auto y2=static_cast<unsigned>(std::clamp(d.y+d.height,0,static_cast<int>(out.height)));
        for (unsigned y=static_cast<unsigned>(std::max(0,d.y))/tile;y*tile<y2;++y)
            for (unsigned x=static_cast<unsigned>(std::max(0,d.x))/tile;x*tile<x2;++x) {
                auto& list=lists[y*cols+x];
                if (list.size()>=256 || ++words>1000000) return false;
                list.push_back(static_cast<std::uint32_t>(i-begin));
            }
    }
    const auto first_sprite=words;
    words+=6*(end-begin);
    Table table(table_width,static_cast<unsigned>((words+table_width-1)/table_width));
    std::size_t at=lists.size()*2;
    for (std::size_t i=0;i<lists.size();++i) {
        table.word(i*2,static_cast<std::uint32_t>(at));
        table.word(i*2+1,static_cast<std::uint32_t>(lists[i].size()));
        for (const auto n:lists[i]) table.word(at++,static_cast<std::uint32_t>(first_sprite+6*n));
    }
    for (std::size_t i=begin;i<end;++i) {
        const auto& op=out.ops[i];
        table.pair(at++,op.destination.x,op.destination.y);
        table.pair(at++,op.destination.width,op.destination.height);
        table.pair(at++,op.source.x,op.source.y);
        table.pair(at++,op.flags,op.flags==4?op.color[0]:op.alpha);
        if (op.flags==4) table.pair(at++,op.source.width,op.source.height);
        else if (op.flags==131) table.word(at++,static_cast<std::uint32_t>(op.alpha));
        else table.word(at++,0);
        table.word(at++,static_cast<std::uint32_t>(op.color[1]));
    }
    out.ops.resize(begin);
    auto& op=out.effect(9);
    op.texture=texture;
    op.content=texture->content;
    op.detail_texture=table.image;
    op.add={texture->canvas_width,texture->canvas_height,static_cast<int>(cols)};
    return true;
}

void normal_picture(GpuCanvas& out,const Texture& t,Rect src,Rect dst,bool alpha) {
    if (!alpha || t.has_mask) { out.picture(t,src,dst,100,{},alpha);return; }
    dst.width=std::min(dst.width,src.width);
    dst.height=std::min(dst.height,src.height);
    if (!out.visible(dst)) return;
    // The key is canvas (0,0), which need not be the crop's first pixel.
    auto& op=out.image(1,t,src,dst);
    op.add={t.canvas_width,t.canvas_height,0};
}

void translucent_picture(GpuCanvas& out,const Texture& t,Rect src,Rect dst,int percent) {
    if (!t.has_mask || percent<=0) return;
    dst.width=std::min(dst.width,src.width);
    dst.height=std::min(dst.height,src.height);
    if (!out.visible(dst)) return;
    out.image(2,t,src,dst).alpha=std::min(100,percent)*256/100;
}

void scaled_sprite(GpuCanvas& out,const Texture& t,Rect src,Rect dst,int percent) {
    if (!out.visible(dst) || percent<1) return;
    if (src.width<1 || src.height<1 || !gpu_rect(src) || !gpu_rect(dst) ||
        !gpu_coord(static_cast<std::int64_t>(src.x)+src.width) ||
        !gpu_coord(static_cast<std::int64_t>(src.y)+src.height)) {out.ok=false;return;}
    constexpr std::int64_t unit=65536;
    const auto left=std::max(0,dst.x),top=std::max(0,dst.y);
    auto& op=out.image(3,t,src,dst);
    op.source={static_cast<int>(src.x*unit+(left-dst.x)*unit*src.width/dst.width),
               static_cast<int>(src.y*unit+(top-dst.y)*unit*src.height/dst.height),
               static_cast<int>(src.width*unit/dst.width),static_cast<int>(src.height*unit/dst.height)};
    op.alpha=std::min(100,percent)*256/100;
}

void blend_animation_frames(GpuCanvas& out,const Texture& first,Point a,const Texture& second,Point b,
                            Rect dst,int first_percent,int second_percent) {
    if (!out.visible(dst)) return;
    auto& op=out.image(4,first,{a.x,a.y,b.x,b.y},dst);
    op.detail_texture=out.acquire(second);
    op.color={(first_percent*256+50)/100,(second_percent*256+50)/100,first.has_mask&&second.has_mask};
    if (!gpu_rect(second.content)) out.ok=false;
}

void box(GpuCanvas& out,int x,int y,int width,int height,const GpuColor& color,int percent) {
    const Rect area{x,y,width,height};
    if (percent<=0 || !out.visible(area)) return;
    if (!gpu_rect(area)) {out.ok=false;return;}
    if (x==0 && y==0 && width==static_cast<int>(out.width) && height==static_cast<int>(out.height) && percent>=100) {
        auto& op=out.ops.emplace_back();
        op.kind=GpuLayerOp::Tint;
        op.color=clamp_color(color);
        op.alpha=255;
        return;
    }
    auto& op=out.effect(5);
    op.destination=area;
    op.color=clamp_color(color);
    op.alpha=std::clamp(percent,0,100)*256/100;
}

void add_rectangle(GpuCanvas& out,Rect area,const GpuColor& color) {
    if (!out.visible(area)) return;
    if (!gpu_rect(area)) {out.ok=false;return;}
    auto& op=out.effect(6);
    op.destination=area;
    op.color=clamp_color(color,-255);
}

} // namespace

inline void paint(GpuCanvas& out,const Texture& t,Rect src,Rect dst,int percent,GpuColor add,bool alpha) {
    out.picture(t,src,dst,percent,add,alpha);
}
} // namespace emberfall::render::effects
