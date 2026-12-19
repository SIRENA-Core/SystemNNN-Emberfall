
namespace {
// First put a complete start image in the previous-pass texture. The mask
// and second endpoint can then be sampled independently without a third map.
bool gpu_layer_wipe(GpuCanvas& out,const Layer& layer,const std::shared_ptr<const Texture>& saved) {
    const auto p=[&](std::size_t i){return value(layer,i);};
    const int w=static_cast<int>(out.width),h=static_cast<int>(out.height);
    const bool simple=layer.effect==59,moving=layer.effect==101;
    const auto get=[&](int i)->const Layer* {
        return i>=0 && static_cast<unsigned>(i)<out.layers.size()?&out.layers[static_cast<unsigned>(i)]:nullptr;
    };
    const auto covers=[&](const auto& t) {return t && t->canvas_width>=w && t->canvas_height>=h;};
    const auto end=get(p(simple?2:1));
    const bool use_start=p(simple?8:moving?5:6)!=0,use_end=p(simple?7:moving?6:7)!=0;
    const auto a=use_start?saved:layer.texture,b=use_end?saved:end?end->texture:nullptr;
    if (!covers(a)) return true;
    const auto scale=[](int n){return clamp_int(std::int64_t{n}*512/100);};
    const int phase=moving?interpolate(layer,scale(p(9)),scale(p(8)),p(3),p(4)):0;
    if (moving && phase==0) {
        out.external=a;
        out.picture(*a,{0,0,w,h},{0,0,w,h},100,{},false);
        return out.ok;
    }
    if (!covers(b)) return true;
    if (moving && phase>=512) {
        out.external=b;
        out.picture(*b,{0,0,w,h},{0,0,w,h},100,{},false);
        return out.ok;
    }
    const auto mask=simple?nullptr:get(p(2));
    if (!simple && (!mask || !covers(mask->texture))) return true;
    if (simple && !supports_wipe(p(1))) return true;
    const Point first=use_start?Point{}:window_origin(out,layer,*a);
    const Point last=use_end?Point{}:window_origin(out,*end,*b);
    if (!gpu_rect(a->content)||!gpu_rect(b->content)) return false;
    auto& start=out.effect(41);
    start.texture=a;
    start.content=a->content;
    start.source={first.x,first.y,w,h};
    if (simple) {
        // The wipe sampler uses unshifted, full-canvas endpoints.
        if (last.x || last.y || b->content.x || b->content.y ||
            b->content.width!=w || b->content.height!=h) return false;
        const auto fixed=[](int x){return clamp_int(std::int64_t{x}*100);};
        const int progress=std::clamp(interpolate(layer,fixed(p(6)),fixed(p(5)),p(3),p(4)),0,10000);
        auto& op=out.ops.emplace_back();
        op.kind=GpuLayerOp::Wipe;
        op.texture=b;op.content=b->content;
        op.color={p(1),progress,10000};
        return prepare_wipe_data(op.wipe_data,out.width,out.height,p(1),static_cast<unsigned>(progress),10000);
    }
    const auto at=window_origin(out,*mask,*mask->texture);
    auto& op=out.effect(layer.effect);
    op.texture=b;op.content=b->content;
    op.detail_texture=mask->texture;
    op.source={last.x,last.y,at.x,at.y};
    if (!gpu_rect(op.source) || !gpu_rect(mask->texture->content)) return false;
    if (moving) {
        op.color[0]=std::clamp(phase>256?512-phase:phase,0,256);
        op.color[1]=p(7)?(phase<256?0:128):std::clamp(phase/4,0,128);
    } else {
        const int progress=interpolate(layer,p(9),p(8),p(4),p(5));
        const int multi=std::clamp(p(3),0,127),minus=256*multi,wide=256+minus;
        op.color[0]=multi;
        op.color[1]=static_cast<int>(std::clamp<std::int64_t>(std::int64_t{progress}*wide/100,0,wide))-minus;
    }
    return true;
}

bool gpu_filter(GpuCanvas& out,const Layer& l,bool background,const AnimationTexture& assets,
                const std::shared_ptr<const Texture>& saved) {
    const auto p=[&](std::size_t i){return value(l,i);};
    const int w=static_cast<int>(out.width),h=static_cast<int>(out.height);
    const Rect canvas{0,0,w,h};
    const auto end=destination(l);
    const auto& t=l.texture;
    switch (l.effect) {
    case 18:case 20:case 29:case 31:case 32:case 33:case 42:case 43:case 50:
    case 128:case 129:
        ordinary(out,l,background);
        break;
    }
    switch (l.effect) {
    case 18: {
        if (l.count>=duration(l)) break;
        constexpr std::array<int,4> steps{-16,-12,16,12};
        const int shift=steps[(duration(l)-l.count)%steps.size()];
        auto& op=out.effect(100);
        if (p(1)) op.destination.y=-shift;else op.destination.x=-shift;
        break;
    }
    case 20: {
        GpuColor rgb{};
        for (std::size_t c=0;c<3;++c) rgb[c]=interpolate(l,0,p(1+c),p(4),p(5));
        add_rectangle(out,canvas,rgb);
        break;
    }
    case 29: {
        const int x=std::max(0,p(6)&~7),y=std::max(0,p(7)&~1);
        const int cols=std::min(std::max(0,p(8)&~7),w-x)/8,rows=std::min(std::max(0,p(9)&~1),h-y)/2;
        if (cols<1 || rows<1) break;
        const auto scale=[](int n){return clamp_int(std::int64_t{n}*256/100);};
        const int a=p(1)?std::clamp(interpolate(l,scale(p(3)),scale(p(2)),p(4),p(5)),0,256):256;
        if (!a) break;
        const auto& noise=l.effect_state->noise;
        const auto count=static_cast<std::size_t>(cols)*static_cast<unsigned>(rows);
        if (count>noise.size()) return false;
        Table table(static_cast<unsigned>(cols),static_cast<unsigned>(rows));
        for (std::size_t i=0;i<count;++i) table.word(i,noise[i]<<1U);
        auto& op=out.effect(29);
        op.detail_texture=table.image;op.alpha=a;
        op.destination={x,y,cols*8,rows*2};
        break;
    }
    case 31: {
        const auto conv=[](int n){return clamp_int(254-(std::int64_t{n}*508)/100);};
        out.effect(31).alpha=std::clamp(interpolate(l,conv(p(4)),conv(p(3)),p(1),p(2)),-254,254);
        break;
    }
    case 32:out.effect(32).alpha=h-1-std::clamp(interpolate(l,0,h-1,p(1),p(2)),0,h-1);break;
    case 33:out.effect(33).alpha=std::clamp(fixed_percent(l,p(3),p(2),p(1),p(4)),0,256);break;
    case 42: {
        if (!assets) break;
        const auto texture=assets("sys/kirakira");
        if (!texture || texture->canvas_width<64 || texture->canvas_height<64) break;
        for (const auto& particle:l.effect_state->particles) {
            const int length=std::clamp(particle.period,5,12),phase=std::clamp(particle.phase,0,length);
            const int peak=(length*7+5)/10;
            const int brightness=phase<=peak?phase*100/peak:(length-phase)*100/std::max(1,length-peak);
            const Rect dst{particle.x,particle.y,64,64};
            if (out.visible(dst)) out.image(42,*texture,{0,0,64,64},dst).alpha=255-brightness*255/100;
        }
        break;
    }
    case 43: {
        const int bw=std::max(1,p(1)),bh=std::max(1,p(2));
        const int x=std::clamp(p(3),0,w),y=std::clamp(p(4),0,h);
        const int rw=std::min(w,clamp_int(std::int64_t{p(3)}+p(5)))-x;
        const int rh=std::min(h,clamp_int(std::int64_t{p(4)}+p(6)))-y;
        if (rw<bw || rh<bh) break;
        Table table(101,1);
        std::uint32_t seed=l.effect_state->seed^(l.count*0x9e3779b9U);
        for (unsigned i=0;i<101;++i) table.word(i,random_next(seed)%16384U);
        auto& op=out.effect(43);
        op.detail_texture=table.image;
        op.destination={x,y,rw/bw*bw,rh/bh*bh};
        op.source={bw,bh,0,0};
        break;
    }
    case 50: {
        if (p(16)<=0) break;
        auto& op=out.effect(50);
        op.destination={0,p(15),w,p(16)};
        if (!gpu_rect(op.destination)) return false;
        for (std::size_t c=0;c<3;++c) {
            op.color[c]=interpolate(l,p(9+c),p(1+c),p(7),p(8));
            op.add[c]=interpolate(l,p(12+c),p(4+c),p(7),p(8));
            if (!gpu_coord(op.color[c]) || !gpu_coord(op.add[c])) return false;
        }
        break;
    }
    case 56: {
        if (!t || t->canvas_width<=0 || t->canvas_height<=0) break;
        if (p(3)<0 || p(3)>4) return false;
        for (int n=p(3)-1;n>=0;--n) {
            const auto& r=l.effect_state->rain[static_cast<std::size_t>(n)];
            const int x=clamp_int(r.x/100),y=clamp_int(r.y/100);
            const int tx=x>0?x-t->canvas_width:x,ty=y>0?y-t->canvas_height:y;
            auto& op=out.image(56,*t,{},{tx,ty,t->canvas_width,t->canvas_height});
            op.add={t->canvas_width,t->canvas_height,0};
        }
        break;
    }
    case 59:case 60:case 101:return gpu_layer_wipe(out,l,saved);
    case 72:
        if (t && t->has_mask)
            out.image(72,*t,{},end).alpha=std::clamp(interpolate(l,p(3),p(1),p(5),p(6)),0,w);
        break;
    case 110: {
        if (!t || !t->has_mask || t->canvas_height<1) break;
        auto& op=out.image(110,*t,{},{end.x,end.y,t->canvas_width,t->canvas_height});
        op.color={fixed_percent(l,p(1),p(2),p(5),p(6)),fixed_percent(l,p(3),p(4),p(5),p(6)),0};
        if (std::abs(op.color[0])>8192 || std::abs(op.color[1])>8192) return false;
        break;
    }
    case 112: {
        if (!t || !t->has_mask) break;
        const int size=std::max(0,p(2)),mode=p(1);
        const int span=clamp_int(std::int64_t{size}+(mode==0?t->canvas_height:
            mode==1?t->canvas_width:std::int64_t{t->canvas_width}+t->canvas_height));
        auto& op=out.image(112,*t,{},{end.x,end.y,t->canvas_width,t->canvas_height});
        op.source={mode,size,clamp_int(std::int64_t{p(3)}*size/100),interpolate(l,0,span,p(4),p(5))};
        op.color={p(6),p(7),p(8)};
        if (!gpu_rect(op.source) || !std::all_of(op.color.begin(),op.color.end(),gpu_coord)) return false;
        break;
    }
    case 124:case 127:case 128:case 129: {
        const bool mask=l.effect==124 || l.effect==127;
        if (mask && !t) break;
        auto& op=mask?out.image(l.effect,*t,l.source,end):out.effect(l.effect);
        op.alpha=std::clamp(fixed_percent(l,p(4),p(3),p(1),p(2)),0,256);
        op.color=mask?GpuColor{p(5)&255,p(6)&255,p(7)&255}:clamp_color({p(5),p(6),p(7)});
        break;
    }
    case 131: {
        if (!t || !t->has_mask) break;
        const int percent=interpolate(l,p(2),p(1),p(3),p(4));
        if (percent) out.image(131,*t,l.source,end).alpha=std::clamp(percent,-25500,25500)*256/100;
        break;
    }
    default:return false;
    }
    return out.ok;
}
} // namespace

bool emit_gpu(std::vector<GpuLayerOp>& ops,const std::array<Layer,32>& layers,unsigned slot,
              int width,int height,bool background,const AnimationTexture& animation,
              bool animation_off,bool speaking,const std::shared_ptr<const Texture>& saved) {
    if (slot>=layers.size() || width<1 || height<1 || width>8192 || height>8192) return false;
    const auto& l=layers[slot];
    if (l.effect!=0 && (!l.effect_state || l.parameters.size()<36)) return false;
    GpuCanvas out{static_cast<unsigned>(width),static_cast<unsigned>(height),layers,ops};
    const auto begin=ops.size();
    AnimationTexture assets;
    if (animation) assets=[&](const std::string& name) {
        out.previous=std::move(out.external);
        out.external=animation(name);
        return out.external;
    };
    bool batch=false;
    if (geometry_effect(l.effect)) geometry(out,l,background);
    else switch (l.effect) {
    case 0:ordinary(out,l,background);break;
    case 12:case 14:case 57:
        ordinary(out,l,background);
        { const auto first=ops.size();falling_sprites(out,l,assets);out.ok=out.ok&&batch_sprites(out,first); }
        break;
    case 13:ordinary(out,l,background);rain(out,l);break;
    case 15:ordinary(out,l,background);sun_rays(out,l);break;
    case 19:buffer_animation(out,layers,l);break;
    case 22:ordinary(out,l,background);kagerou(out,l);break;
    case 23:ordinary(out,l,background);raster(out,l);break;
    case 24:ordinary(out,l,background);water(out,l);break;
    case 26:ordinary(out,l,background);remembered_edges(out,l);break;
    case 27:case 108:wandering_sprites(out,l);batch=true;break;
    case 28:ordinary(out,l,background);circular_mask(out,l);break;
    case 36:stretch(out,l);break;
    case 37:case 122:zoom_in(out,l,l.effect==122);break;
    case 39:ordinary(out,l,background);scrolling_picture(out,l);break;
    case 40:change(out,layers,slot);break;
    case 42:
        out.ok=gpu_filter(out,l,background,assets,saved);
        if (out.ok) {
            const auto first=begin<ops.size() && ops[begin].flags!=42 ? begin+1:begin;
            out.ok=batch_sprites(out,first);
        }
        break;
    case 48:boss_death(out,l);break;
    case 51:ordinary(out,l,background);sun_flare(out,l);break;
    case 55:ordinary(out,l,background);old_film(out,l);break;
    case 62:case 119:draw_spline(out,l,background);break;
    case 63:sprite_animation(out,l);break;
    case 64:turn(out,l);break;
    case 67:perspective(out,l);break;
    case 68:ordinary(out,l,background);curtain(out,l);break;
    case 69:ripple(out,layers,slot,saved);break;
    case 70:petals(out,l);batch=true;break;
    case 71: {
        ordinary(out,l,background);
        const auto first=ops.size();
        old_fireflies(out,l);
        out.ok=out.ok && batch_sprites(out,first);
        break;
    }
    case 74:ordinary(out,l,background);bura(out,l);break;
    case 75:once(out,l,background);break;
    case 76:slash_blur(out,l);break;
    case 78:case 121:dual_mask(out,layers,slot);break;
    case 79:full_animation(out,l,assets);break;
    case 80:staff_roll(out,l,slot,assets);break;
    case 81:shards(out,l);break;
    case 82:clouds(out,l);break;
    case 83:ordinary(out,l,background);shore(out,l);break;
    case 84:fusuma(out,layers,l);break;
    case 85:ordinary(out,l,background);speed_streaks(out,l);break;
    case 86:zantetsu(out,l);break;
    case 90:character_flash(out,l);break;
    case 91:waterfall(out,layers,slot);break;
    case 92:sway(out,layers,slot);break;
    case 93:grass(out,layers,slot);break;
    case 94:draw_wrap(out,l);break;
    case 96:rainbow(out,l);break;
    case 97:bath_window(out,l);break;
    case 98:face_animation(out,layers,slot,speaking);break;
    case 102:rain4(out,l);break;
    case 103:ordinary(out,l,background);target(out,l);break;
    case 104:spiral_sprites(out,l);batch=true;break;
    case 105:movie_warp(out,l);break;
    case 106:chara_noise(out,l);break;
    case 107:character_raster(out,l);break;
    case 109:old_lamp(out,l);break;
    case 111:swimming_fish(out,l);batch=true;break;
    case 120:color_balance(out,l);break;
    case 123:mask_appear(out,layers,slot);break;
    case 130:psychedelic(out,l);break;
    case 132:chara_bure(out,l,slot);break;
    case 133:sentence(out,l);break;
    case 136:taclip(out,l);break;
    case 137:external_animation(out,l,background,assets,animation_off);break;
    case 138:fireflies(out,l);batch=true;break;
    case 139:chara_mosaic(out,l);break;
    case 140:turn_new(out,l);break;
    default:out.ok=gpu_filter(out,l,background,assets,saved);break;
    }
    if (out.ok && batch) out.ok=batch_sprites(out,begin);
    if (!out.ok || ops.size()-begin>16) {
        ops.resize(begin);
        return false;
    }
    return true;
}
