#include "emberfall/layers.hpp"
#include "effects.hpp"
#include "wipes.hpp"
#include "nnn/snapshot.hpp"

#include <algorithm>
#include <atomic>
#include <cmath>
#include <cstring>
#include <limits>
#include <stdexcept>

namespace emberfall::render {
namespace {
// Process-wide monotonic revision source for the message plane. Rebuilding a
// Layers instance (snapshot restore, fresh UI renderer) must never reuse a
// revision still cached by the GPU presenter.
std::uint64_t next_message_revision() noexcept {
    static std::atomic<std::uint64_t> counter{0};
    return counter.fetch_add(1,std::memory_order_relaxed)+1;
}
template<class A,class R> void rectangle_fields(A& a,R& r) { a(r.x,r.y,r.width,r.height); }
template<class A,class S> void surface_fields(A& a,S& s) { a(s.width,s.height,s.rgb); }
template<class A,class S> void effect_fields(A& a,S& s,bool once_state,bool particle_state) {
    a(s.offset_x,s.offset_y,s.distance,s.seed,s.rain_initialized);
    for (auto& p:s.rain) a(p.x,p.y,p.speed_x,p.speed_y,p.random_x,p.random_y);
    a.records(s.noise,max_pixels/16,[](auto& ar,auto& v){ar(v);});
    a(s.noise_phase,s.raster,s.water_count,s.lamp_mode,s.lamp_time,s.lamp_visible);
    a.records(s.fireflies,65536,[](auto& ar,auto& v){ar(v.x,v.y,v.speed_x,v.speed_y,v.frame,v.in,v.keep,v.out,v.phase,v.period);});
    a.records(s.bands,65536,[](auto& ar,auto& v){ar(v.remaining,v.y,v.length,v.strength);});
    a.records(s.drops,65536,[](auto& ar,auto& v){ar(v.x,v.y,v.direction,v.speed,v.length);});
    a.records(s.old_fireflies,65536,[](auto& ar,auto& v){ar(v.x,v.y,v.speed_x,v.speed_y,v.phase,v.period);});
    a.records(s.scratches,65536,[](auto& ar,auto& v){ar(v.x,v.speed,v.change,v.life,v.percent,v.visible);});
    a.records(s.shards,4096,[](auto& ar,auto& v){ar(v.points,v.speed_x,v.speed_y,v.gravity);});
    if (once_state) a(s.once_drawn);
    if (particle_state) a.records(s.particles,300,[](auto& ar,auto& v) {
        ar(v.x,v.y,v.velocity_x,v.velocity_y,v.phase,v.period,v.variant,v.row,v.reverse);
    });
}
using Color = std::array<int,3>;
int arg(const Layer& l,std::size_t i,int def=0) { return i<l.parameters.size() ? l.parameters[i] : def; }
int duration_of(const Layer& l) {
    if (effects::known(l.effect)) return static_cast<int>(effects::duration(l));
    if (l.effect==0) return 99999;
    if (l.effect==8) return 1;
    if (l.effect==54) return 9999;
    return std::max(1,arg(l,0,20));
}
int extent(double value) { return static_cast<int>(std::lround(std::clamp(value,-10000000.0,10000000.0))); }
int mix(int a,int b,double t) { return extent(a+(static_cast<double>(b)-a)*t); }
unsigned channel(int v) { return static_cast<unsigned>(std::clamp(v,0,255)); }

double curve(double tick, int length, int type=0, int delay=0) {
    delay=std::max(0,delay);
    const double duration=std::max(1,length), d=std::max(1,delay);
    const double c=std::clamp(tick,0.0,duration);
    double t=c/duration;
    const int mode=std::max(type,0)%100;
    const double phase=std::fmod(c,2*d)/d;
    switch (mode%15) {
    case 1: t=(c-delay)/std::max(1.0,duration-delay); break;
    case 2: t=c<delay ? c/d : 1; break;
    case 3: t=c<delay ? c/d : (duration-c)/std::max(1.0,duration-delay); break;
    case 4: t=c<delay ? c/d : c>=duration-delay ? (duration-c)/d : 1; break;
    case 5: t=1-std::abs(1-phase); break;
    case 6: t=std::abs(1-phase); break;
    case 7: t=std::fmod(c,d)/d; break;
    case 8: t=1-std::fmod(c,d)/d; break;
    case 9: {
        const double last=duration-4*d, half=std::max(1.0,std::floor(last/2.0)), offset=c-4*d;
        t=c<=4*d ? 1-std::abs(1-phase) : (offset<=half ? offset : last-offset)/half;
        break;
    }
    case 10: t=c<=2*d ? std::fmod(c,d)/d : (c-2*d)/std::max(1.0,duration-2*d); break;
    default: break;
    }
    t=std::clamp(t,0.0,1.0);
    switch (mode/15) {
    case 2: t*=t; break;
    case 3: break; // The original default custom exponent is 100 percent.
    case 4: t=std::sqrt(t); break;
    case 5: t=(1-std::cos(t*3.14159))*0.5; break;
    default: break;
    }
    return ((type/100)%2) ? 1-t : t;
}
Color color(const Layer& l,std::size_t i,int def=0) {
    const int r=arg(l,i,def),g=arg(l,i+1,r);
    return {r,g,arg(l,i+2,g)};
}
template<unsigned scale=255U,unsigned rounding=127U>
void tint(Surface& out,Color value,int alpha) {
    if (alpha<=0) return;
    const std::array<unsigned,3> c{channel(value[0]),channel(value[1]),channel(value[2])};
    const auto a=static_cast<unsigned>(std::min(alpha,static_cast<int>(scale)));
    const auto normalize=[](unsigned value) {
        if constexpr (scale==256U) return value>>8U;
        else return value/scale;
    };
    if (c[0]==c[1] && c[1]==c[2]) {
        if (a==scale) std::fill(out.rgb.begin(),out.rgb.end(),static_cast<Byte>(c[0]));
        else {
            const unsigned inverse=scale-a,bias=c[0]*a+rounding;
            for (auto& pixel:out.rgb) pixel=static_cast<Byte>(normalize(pixel*inverse+bias));
        }
        return;
    }
    for (std::size_t i=0; i<out.rgb.size(); i+=3)
        for (unsigned j=0; j<3; ++j) out.rgb[i+j]=static_cast<Byte>(normalize(out.rgb[i+j]*(scale-a)+c[j]*a+rounding));
}

void copy_opaque_row(Byte* dest,const Byte* source,std::size_t count) {
#if defined(__BYTE_ORDER__) && __BYTE_ORDER__==__ORDER_LITTLE_ENDIAN__
    // Remove the fourth byte of four source pixels at once. The row can be unaligned after clipping.
    while (count>=4) {
        std::uint32_t a,b,c,d;
        std::memcpy(&a,source,4);std::memcpy(&b,source+4,4);
        std::memcpy(&c,source+8,4);std::memcpy(&d,source+12,4);
        const std::uint32_t first=(a&0xffffffU)|(b<<24);
        const std::uint32_t middle=((b>>8)&0xffffU)|(c<<16);
        const std::uint32_t last=((c>>16)&0xffU)|(d<<8);
        std::memcpy(dest,&first,4);std::memcpy(dest+4,&middle,4);std::memcpy(dest+8,&last,4);
        source+=16;dest+=12;count-=4;
    }
#endif
    for (std::size_t i=0;i<count;++i,source+=4,dest+=3) {
        dest[0]=source[0];dest[1]=source[1];dest[2]=source[2];
    }
}

void picture(Surface& out,const Texture& t,Rect src,Rect dst,int percent,Color add,bool use_alpha=true,
             bool color_key=false,bool additive=false,PictureBlend blend=PictureBlend::Standard) {
    if (percent<=0 || src.width<=0 || src.height<=0 || dst.width<=0 || dst.height<=0) return;
    const Rect cut=t.content;
    const int x0=std::max(0,dst.x), y0=std::max(0,dst.y);
    const int x1=static_cast<int>(std::min<std::int64_t>(out.width,std::int64_t{dst.x}+dst.width));
    const int y1=static_cast<int>(std::min<std::int64_t>(out.height,std::int64_t{dst.y}+dst.height));
    if (x1<=x0 || y1<=y0) return;
    color_key=color_key && !t.has_mask;
    if (src.width==dst.width && src.height==dst.height && percent>=100 && add==Color{} && use_alpha && !color_key && !additive && blend==PictureBlend::Standard) {
        const int sx=std::max(src.x,cut.x),sy=std::max(src.y,cut.y);
        const auto ex=std::min(std::int64_t{src.x}+src.width,std::int64_t{cut.x}+cut.width);
        const auto ey=std::min(std::int64_t{src.y}+src.height,std::int64_t{cut.y}+cut.height);
        if (ex>sx && ey>sy)
            blit(t.pixels,out,{sx-cut.x,sy-cut.y,static_cast<int>(ex-sx),static_cast<int>(ey-sy)},
                 {dst.x+sx-src.x,dst.y+sy-src.y},BlendProfile::Source32Mmx);
        return;
    }
    const unsigned opacity=static_cast<unsigned>(std::min(100,percent));
    for (auto& delta:add) delta=std::clamp(delta,-255,255);
    const auto paint_pixel=[&](Byte* dst_pixel,const Byte* src_pixel) {
        if (color_key && t.pixels.rgba.size()>=4 && src_pixel[0]==t.pixels.rgba[0] &&
            src_pixel[1]==t.pixels.rgba[1] && src_pixel[2]==t.pixels.rgba[2]) return;
        if (additive) {
            for (unsigned c=0;c<3;++c)
                dst_pixel[c]=static_cast<Byte>(std::min(255U,static_cast<unsigned>(dst_pixel[c])+channel(src_pixel[c]+add[c])*opacity/100U));
            return;
        }
        if (blend!=PictureBlend::Standard) {
            // The x86 CPicture routines use distinct MMX weight contracts.
            // Keep them explicit; ordinary layer painting retains its profile.
            const unsigned p=opacity*256U/100U,mask=use_alpha?src_pixel[3]:255U;
            if (use_alpha && !mask) return;
            unsigned a=p,inverse=256U-p;
            bool copy=false;
            if (blend==PictureBlend::PcColorAdd && use_alpha) {
                a=p==256U?mask:(mask*p)>>8U;inverse=255U-a;copy=a==255U;
            } else if (blend==PictureBlend::PcTranslucent && use_alpha && mask!=255U) {
                a=(mask*p)>>8U;inverse=255U-a;
            }
            for (unsigned c=0;c<3;++c) {
                const unsigned value=channel(src_pixel[c]+add[c]);
                dst_pixel[c]=static_cast<Byte>(copy?value:(value*a+dst_pixel[c]*inverse)>>8U);
            }
            return;
        }
        const unsigned a=((use_alpha ? src_pixel[3] : 255U)*opacity+50U)/100U;
        if (!a) return;
        for (unsigned c=0;c<3;++c) {
            const unsigned value=channel(src_pixel[c]+add[c]);
            dst_pixel[c]=static_cast<Byte>(a==255U ? value : ((value*a)>>8U)+((dst_pixel[c]*(256U-a))>>8U));
        }
    };
    if (src.width==dst.width && src.height==dst.height) {
        // Unscaled layers only need the clip calculation once per rectangle.
        const auto source_x=std::int64_t{src.x}-dst.x,source_y=std::int64_t{src.y}-dst.y;
        const auto left=std::max(source_x+x0,std::int64_t{cut.x});
        const auto top=std::max(source_y+y0,std::int64_t{cut.y});
        const auto right=std::min(source_x+x1,std::int64_t{cut.x}+cut.width);
        const auto bottom=std::min(source_y+y1,std::int64_t{cut.y}+cut.height);
        if (left>=right || top>=bottom) return;
        const auto dest_x=static_cast<std::size_t>(left-source_x);
        const auto texture_x=static_cast<std::size_t>(left-cut.x);
        const bool copy=!use_alpha && opacity==100 && add==Color{} && !color_key && !additive && blend==PictureBlend::Standard;
        for (auto y=top;y<bottom;++y) {
            auto* dest=out.rgb.data()+(static_cast<std::size_t>(y-source_y)*out.width+dest_x)*3;
            const auto* pixel=t.pixels.rgba.data()+(static_cast<std::size_t>(y-cut.y)*t.pixels.width+texture_x)*4;
            if (copy) copy_opaque_row(dest,pixel,static_cast<std::size_t>(right-left));
            else {
                for (auto x=left;x<right;++x,pixel+=4,dest+=3) paint_pixel(dest,pixel);
            }
        }
        return;
    }
    for (int y=y0; y<y1; ++y) {
        const auto sy=std::int64_t{src.y}+((std::int64_t{y}-dst.y)*src.height)/dst.height-cut.y;
        if (sy<0 || sy>=cut.height) continue;
        auto di=(static_cast<std::size_t>(y)*out.width+static_cast<unsigned>(x0))*3;
        for (int x=x0; x<x1; ++x,di+=3) {
            const auto sx=std::int64_t{src.x}+((std::int64_t{x}-dst.x)*src.width)/dst.width-cut.x;
            if (sx<0 || sx>=cut.width) continue;
            const auto si=(static_cast<std::size_t>(sy)*t.pixels.width+static_cast<unsigned>(sx))*4;
            paint_pixel(out.rgb.data()+di,t.pixels.rgba.data()+si);
        }
    }
}

void shift_screen(Surface& out,int dx,int dy,Color fill,bool color_edges) {
    if (dx==0 && dy==0) return;
    const auto old=out.rgb;
    if (color_edges) tint(out,fill,255);
    const int w=static_cast<int>(out.width),h=static_cast<int>(out.height);
    const int begin=std::max(0,dx),end=std::min(w,w+dx);
    if (end<=begin) return;
    for (int y=std::max(0,dy);y<std::min(h,h+dy);++y) {
        const auto src=(static_cast<std::size_t>(y-dy)*out.width+static_cast<unsigned>(begin-dx))*3;
        const auto dst=(static_cast<std::size_t>(y)*out.width+static_cast<unsigned>(begin))*3;
        std::copy_n(old.data()+src,static_cast<std::size_t>(end-begin)*3,out.rgb.data()+dst);
    }
}
bool known(int e) {
    switch (e) {
    case -1: case 0: case 1: case 2: case 8: case 9: case 10: case 11: case 17:
    case 52: case 54: case 61: case 65: case 66: case 73: case 99: case 100: return true;
    default: return false;
    }
}
void configure_basic(Layer& layer,int width,int height) {
    if (!known(layer.effect) || layer.effect<=1) return;
    auto& p=layer.parameters;
    const auto given=p.size();
    p.resize(std::max<std::size_t>(given,37),0);
    const auto def=[&](std::size_t i,int value) { if (i>=given) p[i]=value; };
    const auto rgb=[&](std::size_t i,int value=0) {
        def(i,value);def(i+1,p[i]);def(i+2,p[i+1]);
    };
    // SETEFFECT accepts omitted arguments; EFFECT in a PC slot does not carry
    // their original count. Store the effective defaults before zero padding
    // the fixed-size save record, keeping explicitly supplied zeroes intact.
    def(0,20);
    switch (layer.effect) {
    case 2: case 10: case 11: case 54: rgb(1);break;
    case 8: def(1,50);break;
    case 9:
        def(1,50);def(2,100);def(8,width);def(9,height);
        for (unsigned i=0;i<4;++i) def(10+i,p[6+i]);
        for (unsigned i=0;i<3;++i) def(18+i,p[15+i]);
        break;
    case 17: def(1,1);def(2,p[1]);rgb(3,255);break;
    case 61:
        def(2,1);def(3,1);def(4,std::max(1,p[0]));
        def(11,100);def(12,p[11]);
        for (unsigned base:{13U,19U,27U})
            for (unsigned i=0;i<4;++i) def(base+i,p[3+i]);
        def(23,100);def(24,100);def(25,p[23]);def(26,p[24]);
        for (unsigned i=0;i<3;++i) def(34+i,p[31+i]);
        break;
    case 65:
        def(3,100);def(4,p[3]);def(5,p[3]);def(6,p[4]);
        def(10,100);def(11,100);
        for (unsigned i=0;i<3;++i) def(18+i,p[15+i]);
        break;
    case 99:
        rgb(1);for (unsigned i=0;i<3;++i) def(4+i,p[1+i]);
        def(7,1);break;
    case 100: def(1,20);def(3,25);def(4,25);rgb(8);break;
    default:break;
    }
}
bool animated(int e) { return e==9 || e==10 || e==11 || e==17 || e==52 || e==61 || e==65 || e==99 || e==100; }
double phase(const Layer& l,int loop,int length,int type,int delay) {
    const double n=std::max(1,length),c=l.count;
    return curve(loop ? std::fmod(c,n) : c,length,type,delay);
}
int movement_offset(int from,int to,int progress,int type) {
    const auto delta=static_cast<std::int64_t>(to)-from;
    if (type==0) return static_cast<int>(std::clamp<std::int64_t>(from+delta*progress/1000,-10000000,10000000));
    const double t=progress*0.001;
    const auto truncate=[](double value) { return static_cast<int>(std::clamp(value,-10000000.0,10000000.0)); };
    if (type==1) return truncate(from+std::trunc(static_cast<double>(delta)*(1-std::cos(t*3.14159))*0.5+0.5));
    if (type==2) return truncate(2*t*(1-t)*from+t*t*to+0.5);
    return 0;
}
void scale_about(Rect& dst,double sx,double sy,double anchor_x,double anchor_y,double center_x,double center_y) {
    dst.x=extent(center_x-anchor_x*sx); dst.y=extent(center_y-anchor_y*sy);
    dst.width=extent(dst.width*sx); dst.height=extent(dst.height*sy);
}
void draw_capture_picture(Surface& out,const Layer& layer) {
    if (!layer.texture) return;
    Rect dst=effects::destination(layer),src=layer.source;
    dst.width=src.width=std::min(src.width,dst.width);
    dst.height=src.height=std::min(src.height,dst.height);
    picture(out,*layer.texture,src,dst,100,{},!layer.opaque);
}
bool reads_capture(const Layer& layer) {
    switch (layer.effect) {
    case 2: return layer.count || arg(layer,4);
    case 59: return arg(layer,7) || arg(layer,8);
    case 60: return arg(layer,6) || arg(layer,7);
    case 69: return arg(layer,15) || (arg(layer,1)!=-1 && arg(layer,16));
    case 101: return arg(layer,5) || arg(layer,6);
    default: return false;
    }
}
// Geometry and animation decisions belong to the engine, independent of
// whether pixels are painted immediately or encoded into an operation list.
template<class Paint,class Shift>
bool draw_basic(const Layer& l,const Surface& out,bool background,Paint paint,Shift shift) {
    const int duration=duration_of(l);
    int shake_x=0, shake_y=0;
    if (l.effect==100) {
        const double strength=arg(l,11) ? curve(l.count,duration,arg(l,12),arg(l,13)) : 1.0;
        auto wave=[&](int amplitude,int speed) {
            double p=std::fmod(1.0*arg(l,6)+std::fmod(static_cast<double>(l.count)*speed,100.0)+50.0,100.0);
            if (p<0) p+=100;
            return extent(amplitude*strength*(1.0-std::abs(p-50.0)/25.0));
        };
        shake_x=wave(arg(l,1,20),arg(l,3,25)); shake_y=wave(arg(l,2),arg(l,4,25));
        if (arg(l,5)==1) return shift(shake_x,shake_y,color(l,8),arg(l,7)!=0);
    }
    if (!l.texture) return true;
    const auto& tex=*l.texture;
    Rect dst=effects::destination(l);
    Rect src=l.source;
    src.width=std::min(src.width,dst.width); src.height=std::min(src.height,dst.height);
    dst.width=src.width; dst.height=src.height;
    int opacity=100;
    bool use_alpha=l.effect!=0 || !background;
    Color add{};
    if (l.effect==8) opacity=arg(l,1,50);
    if (l.effect==9) {
        const double f=curve(l.count,duration,arg(l,3),arg(l,4));
        opacity=mix(arg(l,2,100),arg(l,1,50),f);
        if (arg(l,5)) {
            const int x=mix(arg(l,10,arg(l,6)),arg(l,6),f),y=mix(arg(l,11,arg(l,7)),arg(l,7),f);
            const int w=mix(arg(l,12,arg(l,8,static_cast<int>(out.width))),arg(l,8,static_cast<int>(out.width)),f);
            const int h=mix(arg(l,13,arg(l,9,static_cast<int>(out.height))),arg(l,9,static_cast<int>(out.height)),f);
            const int left=std::max(dst.x,x),top=std::max(dst.y,y);
            src.x+=left-dst.x; src.y+=top-dst.y;
            dst.width=src.width=std::min(dst.x+dst.width,x+w)-left;
            dst.height=src.height=std::min(dst.y+dst.height,y+h)-top;
            dst.x=left; dst.y=top;
        }
        if (arg(l,14)) {
            const double t=curve(l.count,duration,arg(l,21),arg(l,22));
            for (unsigned j=0;j<3;++j) add[j]=mix(arg(l,18+j,arg(l,15+j)),arg(l,15+j),t);
        }
    } else if (l.effect==65) {
        const double f=curve(l.count,duration,arg(l,7),arg(l,8));
        const int ex=arg(l,3,100),ey=arg(l,4,ex);
        const double sx=mix(arg(l,5,ex),ex,f)/100.0, sy=mix(arg(l,6,ey),ey,f)/100.0;
        if (arg(l,9)) opacity=mix(arg(l,11,100),arg(l,10,100),curve(l.count,duration,arg(l,12),arg(l,13)));
        src={0,0,tex.canvas_width,tex.canvas_height}; dst.width=src.width; dst.height=src.height;
        scale_about(dst,sx,sy,src.width*0.5+arg(l,1),src.height*0.5+arg(l,2),dst.x+0.5*out.width,dst.y+0.5*out.height);
        if (arg(l,14)) {
            const double t=curve(l.count,duration,arg(l,21),arg(l,22));
            for (unsigned j=0;j<3;++j) add[j]=mix(arg(l,18+j,arg(l,15+j)),arg(l,15+j),t);
        }
    } else if (l.effect==61) {
        const int progress=extent(1000*phase(l,arg(l,3,1),arg(l,4,duration),arg(l,5),arg(l,6)));
        dst.x+=movement_offset(arg(l,7),arg(l,9),progress,arg(l,1));
        dst.y+=movement_offset(arg(l,8),arg(l,10),progress,arg(l,1));
        opacity=mix(arg(l,12,arg(l,11,100)),arg(l,11,100),phase(l,arg(l,13,arg(l,3,1)),arg(l,14,arg(l,4,duration)),arg(l,15,arg(l,5)),arg(l,16,arg(l,6))));
        const double z=phase(l,arg(l,19,arg(l,3,1)),arg(l,20,arg(l,4,duration)),arg(l,21,arg(l,5)),arg(l,22,arg(l,6)));
        const int ex=arg(l,23,100),ey=arg(l,24,100);
        const double sx=mix(arg(l,25,ex),ex,z)/100.0,sy=mix(arg(l,26,ey),ey,z)/100.0;
        src={0,0,tex.canvas_width,tex.canvas_height}; dst.width=src.width; dst.height=src.height;
        scale_about(dst,sx,sy,src.width*0.5,src.height*0.5,dst.x+src.width*0.5,dst.y+src.height*0.5);
        use_alpha=arg(l,2,1)!=0;
        const double c=phase(l,arg(l,27,arg(l,3,1)),arg(l,28,arg(l,4,duration)),arg(l,29,arg(l,5)),arg(l,30,arg(l,6)));
        for (unsigned j=0;j<3;++j) add[j]=mix(arg(l,34+j,arg(l,31+j)),arg(l,31+j),c);
    } else if (l.effect==99) {
        const auto target=color(l,1);
        const double t=curve(l.count,duration,arg(l,8),arg(l,9));
        for (unsigned j=0;j<3;++j) add[j]=mix(arg(l,4+j,target[j]),target[j],t);
        use_alpha=arg(l,7,1)!=0;
    } else if (l.effect==100) {
        dst.x+=shake_x; dst.y+=shake_y;
    }
    return paint(dst,src,opacity,add,use_alpha&&!l.opaque);
}
void draw(Surface& out,const std::array<Layer,32>& slots,unsigned slot,unsigned screen_slot,Surface& saved,
          std::shared_ptr<const Texture>* capture_cache,
          const Layers::TextureReader& animation,bool animation_off,bool speaking,bool chart=false) {
    const auto& l=slots[slot];
    if (!l.enabled || l.effect==66) return; // BUFFER keeps the picture available without drawing the slot.
    const bool background=slot<4 || slot+1==screen_slot;
    if (effects::known(l.effect) || (chart && l.effect==0)) {
        effects::draw(out,slots,slot,saved,background,animation,animation_off,speaking); return;
    }
    const int duration=duration_of(l);
    if (l.effect==73) {
        draw_capture_picture(out,l);
        // Suppress side effects for previews. A deferred GPU GET is committed
        // once, at its original slot, before a later frame can read it.
        if (capture_cache) {
            saved=out;
            capture_cache->reset();
        }
        return;
    }
    if (l.effect==54) { tint(out,color(l,1),255); return; }
    if ((l.effect==10 || l.effect==11 || l.effect==17) && l.texture) {
        Rect src=l.source;
        auto dst=effects::destination(l);
        src.width=std::min(src.width,dst.width); src.height=std::min(src.height,dst.height);
        picture(out,*l.texture,src,{dst.x,dst.y,src.width,src.height},
                100,{},!background && !l.opaque);
    }
    if (l.effect==10 || l.effect==11) {
        const double f=curve(l.count,duration,arg(l,4),arg(l,5));
        tint(out,color(l,1),extent(255*(l.effect==10 ? 1-f : f))); return;
    }
    if (l.effect==17) {
        const auto on=std::max(0,arg(l,1,1)),off=std::max(0,arg(l,2,on));
        const auto period=std::max<std::int64_t>(1,std::int64_t{on}+off);
        if (l.count>=static_cast<unsigned>(duration) || l.count%period<on) tint(out,color(l,3,255),255);
        return;
    }
    if (l.effect==2 && !saved.rgb.empty() && (l.count || arg(l,4))) { out=saved; return; }
    if (l.effect==2 && !l.texture) { tint(out,color(l,1),255); return; }
    draw_basic(l,out,background,
        [&](Rect dst,Rect src,int opacity,Color add,bool alpha) {
            picture(out,*l.texture,src,dst,opacity,add,alpha);
            return true;
        },
        [&](int x,int y,Color fill,bool flag) {
            shift_screen(out,x,y,fill,flag);
            return true;
        });
}
} // namespace

double effects::progress(double tick,int length,int type,int delay) { return curve(tick,length,type,delay); }
void effects::paint(Surface& out,const Texture& tex,Rect src,Rect dst,int percent,std::array<int,3> add,bool alpha) {
    picture(out,tex,src,dst,percent,add,alpha);
}
void paint_texture(Surface& out,const Texture& texture,Rect source,Point origin,int opacity) {
    picture(out,texture,source,{origin.x,origin.y,source.width,source.height},opacity,{});
}
void paint_texture(Surface& out,const Texture& texture,Rect source,Point origin,const PictureStyle& style) {
    picture(out,texture,source,{origin.x,origin.y,source.width,source.height},style.opacity,style.add,
            style.alpha && texture.has_mask,style.alpha && style.color_key,style.additive,style.blend);
}
void paint_rectangle(Surface& out,Rect bounds,std::array<int,3> color,int opacity) {
    if (opacity<=0 || bounds.width<=0 || bounds.height<=0) return;
    if (bounds.x<=0 && bounds.y<=0 && std::int64_t{bounds.x}+bounds.width>=out.width &&
        std::int64_t{bounds.y}+bounds.height>=out.height) {
        // CTransBoxFill uses floor(percent*256/100), then a truncating /256.
        // Reuse the tint loop without per-pixel texture coordinates or sampling.
        tint<256U,0U>(out,color,std::min(opacity,100)*256/100);return;
    }
    Texture solid;
    solid.content={0,0,1,1};solid.pixels={1,1,{static_cast<Byte>(channel(color[0])),
        static_cast<Byte>(channel(color[1])),static_cast<Byte>(channel(color[2])),255}};
    picture(out,solid,{0,0,1,1},bounds,opacity,{},false,false,false,PictureBlend::PcTranslucent);
}

Layers::Layers(int width,int height,unsigned layer_count) {
    if (width<=0 || height<=0 || width>static_cast<int>(max_dimension) || height>static_cast<int>(max_dimension)
        || static_cast<std::uint64_t>(width)*static_cast<unsigned>(height)>max_pixels)
        throw std::invalid_argument("Invalid game canvas size");
    if (layer_count!=16 && layer_count!=32) throw std::invalid_argument("Invalid game layer count");
    screen_slot_=layer_count-1;
    message_revision_=next_message_revision();
    output_={static_cast<unsigned>(width),static_cast<unsigned>(height),std::vector<Byte>(static_cast<std::size_t>(width)*static_cast<unsigned>(height)*3)};
    clear_all();
}
void Layers::clear(unsigned slot) {
    auto& l=slots_.at(slot);
    l={}; l.source=l.from=l.to={0,0,static_cast<int>(output_.width),static_cast<int>(output_.height)};
    invalidate();
}
void Layers::clear_all() {
    if (presented_gpu_pending_) materialize_gpu_pending();
    for (unsigned i=0;i<slots_.size();++i) clear(i);
    scene_base_={};
    story_output_={};
    gpu_story_base_=false;
    gpu_scene_unbuilt_=false;
    gpu_wipe_ops_.clear();
    gpu_pending_scene_.reset(); gpu_staged_scene_.reset();
    // Script mutations do not erase the frame that is still on screen.
}
void Layers::bind(unsigned slot,std::shared_ptr<const Texture> texture,bool preload) {
    auto& l=slots_.at(slot);
    if (l.effect==97 && l.effect_state && (l.texture!=texture || arg(l,8)!=0))
        l.effect_state->condensation.clear();
    l.texture=std::move(texture);
    if (!preload && l.texture) {
        l.enabled=true;
        l.source=l.from=l.to={0,0,l.texture->canvas_width,l.texture->canvas_height};
    }
    invalidate();
}
void Layers::rectangle(unsigned slot,Rect from,Rect to) {
    auto& l=slots_.at(slot); l.from=from; l.to=to; invalidate();
}
bool Layers::effect(unsigned slot,int number,std::vector<std::int32_t> parameters,const FragmentMesh* mesh) {
    if (number==-1) { clear(slot); return true; }
    auto& l=slots_.at(slot);
    if (number==1) return true; // MAE retains the preceding effect and its counter.
    if (((number==40 || number==59 || number==123) && parameters.size()<2) ||
        ((number==60 || number==101) && parameters.size()<3)) return true;
    const bool continues=number==l.effect && (number==70 || number==71) && parameters.size()>12 && parameters[12]!=0;
    auto state=continues || (number==83 && l.effect==83)?l.effect_state:nullptr;
    const bool continues_animation=number==137 && l.effect==137 && l.enabled && l.parameters.size()>7 && l.parameters[7]==0;
    const int previous_animation=continues_animation ? effects::animation_frame(l,animation_off_) : 0;
    l.effect=number; l.parameters=std::move(parameters); l.enabled=true; l.opaque=false; l.count=0; invalidate();
    l.effect_state=std::move(state);
    if (effects::known(number)) effects::configure(l,slot,static_cast<int>(output_.width),static_cast<int>(output_.height),mesh);
    else configure_basic(l,static_cast<int>(width()),static_cast<int>(height()));
    if (continues_animation) { l.parameters[13]=1;l.parameters[15]=previous_animation; }
    return known(number) || effects::known(number);
}
bool Layers::restore_layer(unsigned slot,Layer layer,const FragmentMesh* mesh) {
    auto& l=slots_.at(slot);
    l=std::move(layer);
    const auto number=l.effect;
    const bool has_state=static_cast<bool>(l.effect_state);
    if (l.enabled && effects::known(number)) effects::configure(l,slot,static_cast<int>(width()),static_cast<int>(height()),mesh);
    else if (l.enabled) configure_basic(l,static_cast<int>(width()),static_cast<int>(height()));
    if (l.enabled && number==94 && !has_state) {
        l.effect_state->offset_x=arg(l,14)%static_cast<int>(width());
        l.effect_state->offset_y=arg(l,15)%static_cast<int>(height());
    }
    invalidate();
    return known(number) || effects::known(number);
}
unsigned Layers::duration(unsigned slot) const { return static_cast<unsigned>(duration_of(slots_.at(slot))); }
Rect Layers::destination(unsigned slot) const { return effects::destination(slots_.at(slot)); }
std::vector<std::int32_t> Layers::save_parameters(unsigned slot) const {
    const auto& layer=slots_.at(slot);
    auto parameters=layer.parameters;
    if (layer.effect==94 && layer.effect_state) {
        parameters.resize(std::max<std::size_t>(parameters.size(),16),0);
        // The PC keeps POLESCROLL's accumulated displacement in EFFECT.para.
        // Its counter can wrap independently, so count * velocity is insufficient.
        parameters[12]=static_cast<std::int32_t>(layer.count);
        parameters[13]=0;
        parameters[14]=layer.effect_state->offset_x;
        parameters[15]=layer.effect_state->offset_y;
    }
    return parameters;
}
void Layers::set_speaking(bool value) noexcept {
    if (speaking_==value) return;
    speaking_=value;
    for (const auto& layer:slots_) if (layer.enabled && layer.effect==98) { invalidate();break; }
}
namespace {
using ChartRanges=std::array<std::pair<unsigned,unsigned>,3>;
ChartRanges chart_ranges(unsigned center) noexcept {
    return {{{0,center},{center+1,14},{14,16}}};
}
bool chart_layer(const Layer& layer) noexcept { return layer.enabled && layer.effect!=-1 && layer.effect!=66; }
bool chart_composite_layer(const Layer& layer) noexcept {
    if (!chart_layer(layer)) return false;
    // Only source-over or opaque drawing can be extracted as a separate
    // overlay. All other effects need the actual pixels beneath their slot.
    switch (layer.effect) {
    case 0: case 1: case 8: case 9: case 10: case 11: case 17: case 19:
    case 36: case 39: case 52: case 54: case 61: case 62: case 63: case 65:
    case 75: case 79: case 94: case 98: case 99: case 119: case 137:
        return false;
    default:
        return true;
    }
}
template<class Plane> bool chart_extent(const Plane& plane,std::size_t row_bytes,unsigned height) {
    return plane.pixels && plane.stride>=row_bytes && plane.size>=row_bytes &&
        height-1U<=(plane.size-row_bytes)/plane.stride;
}
std::size_t chart_sample(unsigned pixel,unsigned source,unsigned destination) {
    // Expanding the input plane must put each pixel back at the logical
    // coordinate used to sample it when reading the composed frame out.
    if (source<destination) return ((std::size_t{pixel}+1)*source-1)/destination;
    return std::size_t{pixel}*source/destination;
}
std::vector<std::size_t> chart_columns(unsigned source_width,unsigned width,unsigned channels) {
    std::vector<std::size_t> columns(width);
    for (unsigned x=0;x<width;++x)
        columns[x]=chart_sample(x,source_width,width)*channels;
    return columns;
}
void chart_over(Surface& out,ChartLayerSource pane,const std::vector<std::size_t>& columns,
                unsigned source_height,bool require_opaque=false) {
    if (!pane.pixels) return;
    auto* dst=out.rgb.data();
    for (unsigned y=0;y<out.height;++y) {
        const auto* row=pane.pixels+chart_sample(y,source_height,out.height)*pane.stride;
        for (const auto offset:columns) {
            const auto* src=row+offset;
            const unsigned alpha=pane.opaque?255U:src[3];
            if (require_opaque && alpha!=255) throw std::invalid_argument("Chart base must be opaque");
            if (alpha==255) std::copy_n(src,3,dst);
            else if (alpha)
                for (unsigned c=0;c<3;++c)
                    dst[c]=static_cast<Byte>(std::min(255U,src[c]+(dst[c]*(255U-alpha)+127U)/255U));
            dst+=3;
        }
    }
}

bool keeps_once_pixels(const std::array<Layer,32>& layers,std::uint32_t hidden,unsigned screen_slot) {
    const auto background=[](const Layer& layer) {
        return layer.enabled && ((layer.texture && layer.effect!=66) || layer.effect==54 || layer.effect==79);
    };
    // The expanded PC renderer also checks layer 30 before clearing the frame.
    if (!std::any_of(layers.begin(),layers.begin()+4,background) &&
        (screen_slot!=31 || !background(layers[30]))) return false;
    for (unsigned slot=0;slot<=screen_slot;++slot) {
        const auto& layer=layers[slot];
        if (!(hidden&(std::uint32_t{1}<<slot)) && layer.enabled && layer.effect==75 && layer.texture) return true;
    }
    return false;
}
void blend_message_plane(Surface& out,const Byte* pixels,std::size_t stride) {
    for (unsigned y=0;y<out.height;++y) {
        const auto* overlay=pixels+std::size_t{y}*stride;
        auto* dst=out.rgb.data()+std::size_t{y}*out.width*3;
        for (unsigned x=0;x<out.width;++x,overlay+=4,dst+=3) {
            const unsigned alpha=overlay[3];
            if (alpha==255U) std::copy_n(overlay,3,dst);
            else if (alpha!=0U) {
                const unsigned remain=255U-alpha;
                for (unsigned c=0;c<3;++c)
                    dst[c]=static_cast<Byte>(std::min(255U,overlay[c]+(dst[c]*remain+127U)/255U));
            }
        }
    }
}
}
bool Layers::screen_layer_active() const noexcept {
    const auto& layer=slots_[screen_slot_];
    return !overlapping() && (screen_backdrop_ ||
        (!(hidden_&(std::uint32_t{1}<<screen_slot_)) && layer.enabled && layer.effect!=-1 && layer.effect!=66));
}

void Layers::capture_screen_layer(bool enable,OverlapDecoration backdrop) {
    const bool decorated=enable && static_cast<bool>(backdrop);
    if (capture_screen_layer_==enable && static_cast<bool>(screen_backdrop_)==decorated) return;
    capture_screen_layer_=enable;
    screen_backdrop_=decorated ? std::move(backdrop) : OverlapDecoration{};
    if (!enable) screen_layer_.reset();
    else invalidate();
}

bool ScreenLayerFrame::captures_screen() const noexcept {
    const auto& layer=slots_[screen_slot_];
    return draw_last_ && layer.enabled && layer.effect==73;
}

Surface ScreenLayerFrame::capture_without_ui() const {
    auto result=scene_;
    if (captures_screen()) draw_capture_picture(result,slots_[screen_slot_]);
    return result;
}

void ScreenLayerFrame::composite(Byte* pixels,std::size_t stride,bool show_backdrop) {
    if (!pixels || stride<std::size_t{width()}*4) throw std::invalid_argument("Invalid message plane");
    output_.width=width();
    output_.height=height();
    output_.rgb.resize(scene_.rgb.size());
    const auto& background=show_backdrop && !decorated_scene_.rgb.empty() ? decorated_scene_ : scene_;
    for (unsigned y=0;y<height();++y) {
        const auto* overlay=pixels+std::size_t{y}*stride;
        const auto offset=std::size_t{y}*width()*3;
        const auto* scene=background.rgb.data()+offset;
        auto* result=output_.rgb.data()+offset;
        for (unsigned x=0;x<width();++x,overlay+=4,scene+=3,result+=3) {
            const unsigned remain=255U-overlay[3];
            for (unsigned channel=0;channel<3;++channel)
                result[channel]=static_cast<Byte>(std::min(255U,overlay[channel]+(scene[channel]*remain+127U)/255U));
        }
    }
    const auto animation=[this](const std::string& name) {
        for (const auto& item:animation_)
            if (item.first==name) return item.second;
        return std::shared_ptr<const Texture>{};
    };
    const auto& layer=slots_[screen_slot_];
    const auto& state=layer.effect_state;
    const bool once_drawn=state && state->once_drawn;
    if (captures_screen()) draw_capture_picture(output_,layer);
    else if (draw_last_) draw(output_,slots_,screen_slot_,screen_slot_,saved_,nullptr,animation,animation_off_,speaking_);
    if (state) state->once_drawn=once_drawn;
    const auto* rgb=output_.rgb.data();
    for (unsigned y=0;y<height();++y) {
        auto* row=pixels+std::size_t{y}*stride;
        for (unsigned x=0;x<width();++x,row+=4,rgb+=3) {
            std::copy_n(rgb,3,row);
            row[3]=255;
        }
    }
}

void Layers::set_message_plane(std::shared_ptr<const MessagePlane> plane,MessageDecoration backdrop,
                               bool draw_screen_slot,std::vector<GpuLayerOp> backdrop_ops) {
    const bool had_backdrop=static_cast<bool>(message_backdrop_);
    const bool has_backdrop=static_cast<bool>(backdrop);
    const bool plane_identity_changed=!message_plane_active_ || message_plane_!=plane;
    const bool changed=plane_identity_changed ||
        had_backdrop || has_backdrop || message_draw_screen_slot_!=draw_screen_slot;
    message_plane_=std::move(plane);
    message_backdrop_=std::move(backdrop);
    backdrop_ops_=std::move(backdrop_ops);
    message_draw_screen_slot_=draw_screen_slot;
    if (!message_plane_active_) {
        message_plane_active_=true;
        if (story_output_.rgb.empty() && !overlapping()) dirty_=true;
        story_dirty_=true;
        ++revision_;
        message_revision_=next_message_revision();
    } else if (changed) {
        story_dirty_=true;
        ++revision_;
        // The GPU plane texture depends only on plane identity; repeated calls
        // with the same shared_ptr (backdrop/draw_screen_slot refreshes) must
        // keep the revision so the texture upload stays cached.
        if (plane_identity_changed) message_revision_=next_message_revision();
    }
}

void Layers::clear_message_plane() noexcept {
    if (!message_plane_active_) return;
    // Preserve the last presented clean frame before its plane disappears.
    if (presented_gpu_pending_) materialize_gpu_pending();
    if (gpu_scene_unbuilt_) {
        // The GPU-scene CPU bitmap was never built; force a recomposition.
        dirty_=true;
        gpu_scene_unbuilt_=false;
    }
    gpu_wipe_ops_.clear();
    gpu_pending_scene_.reset(); gpu_staged_scene_.reset();
    message_plane_.reset();
    message_backdrop_={};
    backdrop_ops_.clear();
    message_plane_active_=false;
    message_draw_screen_slot_=true;
    story_dirty_=false;
    gpu_story_base_=false;
    output_changed_=true;
    ++revision_;
    message_revision_=next_message_revision();
}

namespace {
bool valid_plane_dimensions(const Surface& out,const MessagePlane& plane) {
    return plane.width==out.width && plane.height==out.height &&
        plane.stride>=std::size_t{out.width}*4 &&
        plane.rgba.size()>=std::size_t{out.height-1U}*plane.stride+std::size_t{out.width}*4;
}
bool story_draws_last(const std::array<Layer,32>& slots,std::uint32_t hidden,unsigned last) {
    const auto& layer=slots[last];
    return !(hidden&(std::uint32_t{1}<<last)) && layer.enabled && layer.effect!=66;
}
// Keep every intermediate value of the GPU picture shader (32-bit integer
// arithmetic) inside int32 so it matches the CPU's int64 computation.
bool gpu_rect_safe(const Rect& src,const Rect& dst,const Rect& content,int canvas_w,int canvas_h) {
    constexpr auto max_i32=std::numeric_limits<std::int32_t>::max();
    constexpr auto min_i32=std::numeric_limits<std::int32_t>::min();
    const auto fits=[](std::int64_t value) { return value>=min_i32 && value<=max_i32; };
    if (!fits(std::int64_t{dst.x}+dst.width) || !fits(std::int64_t{dst.y}+dst.height)) return false;
    if (!fits(std::int64_t{content.x}+content.width) || !fits(std::int64_t{content.y}+content.height)) return false;
    if (dst.width<=0 || dst.height<=0 || src.width<=0 || src.height<=0) return true;
    const auto x0=std::max<std::int64_t>(0,dst.x), y0=std::max<std::int64_t>(0,dst.y);
    const auto x1=std::min<std::int64_t>(canvas_w,std::int64_t{dst.x}+dst.width);
    const auto y1=std::min<std::int64_t>(canvas_h,std::int64_t{dst.y}+dst.height);
    if (x1<=x0 || y1<=y0) return true;
    const auto max_dx=x1-1-std::int64_t{dst.x}, max_dy=y1-1-std::int64_t{dst.y};
    if (max_dx>max_i32 || max_dy>max_i32) return false;
    const auto axis=[&](std::int64_t span,std::int64_t d_extent,std::int64_t s_extent,std::int64_t s_origin) {
        if (span<0 || d_extent<=0 || s_extent<=0) return false;
        const auto numerator=span*s_extent;
        if (numerator>max_i32) return false;
        return fits(s_origin+numerator/d_extent);
    };
    return axis(max_dx,dst.width,src.width,src.x) && axis(max_dy,dst.height,src.height,src.y);
}
// Keep the GPU blur shaders' 32-bit coordinate arithmetic in range. Mirrors
// the identical check in crates/emberfall-gpu/src/layer_compose.rs; the C++
// emitter falls back to the software path whenever this returns false.
bool gpu_blur_safe(const Rect& dst,const Rect& content,int canvas_w,int canvas_h,int kx,int ky) {
    constexpr auto max_i32=std::numeric_limits<std::int32_t>::max();
    constexpr auto min_i32=std::numeric_limits<std::int32_t>::min();
    const auto fits=[](std::int64_t value) { return value>=min_i32 && value<=max_i32; };
    if (kx<1 || ky<1 || kx>256 || ky>256 || std::int64_t{kx}*ky>256) return false;
    const auto dx=std::int64_t{dst.x}, dy=std::int64_t{dst.y};
    const auto dw=std::int64_t{dst.width}, dh=std::int64_t{dst.height};
    const auto cx=std::int64_t{content.x}, cy=std::int64_t{content.y};
    const auto cw=std::int64_t{content.width}, ch=std::int64_t{content.height};
    const auto w=std::int64_t{canvas_w}, h=std::int64_t{canvas_h};
    const auto kx64=std::int64_t{kx}, ky64=std::int64_t{ky};
    if (!fits(dx+dw) || !fits(dy+dh) || !fits(cx+cw) || !fits(cy+ch)) return false;
    if (!fits(-cx) || !fits(-cy) || !fits(-dx) || !fits(-dy)) return false;
    if (!fits(w-dx) || !fits(h-dy)) return false;
    if (!fits(dx+cx-kx64) || !fits(dx+cx+kx64)) return false;
    if (!fits(dy+cy-ky64) || !fits(dy+cy+ky64)) return false;
    if (!fits(dx+dw-kx64) || !fits(dx+dw+kx64)) return false;
    if (!fits(dy+dh-ky64) || !fits(dy+dh+ky64)) return false;
    if (!fits(cx+cw+kx64) || !fits(cy+ch+ky64)) return false;
    if (!fits(dx+cx+cw+kx64) || !fits(dx+cx+cw-kx64)) return false;
    if (!fits(dy+cy+ch+ky64) || !fits(dy+cy+ch-ky64)) return false;
    if (!fits(-dx-kx64) || !fits(w-dx+kx64)) return false;
    if (!fits(-dy-ky64) || !fits(h-dy+ky64)) return false;
    if (!fits(-dx-cx) || !fits(w-dx-cx)) return false;
    if (!fits(-dy-cy) || !fits(h-dy-cy)) return false;
    return true;
}
}
void Layers::rebuild_story_base(const GpuScene* snapshot) {
    if (!snapshot) gpu_pending_scene_.reset();
    const auto& slots=snapshot?snapshot->slots:slots_;
    const auto hidden=snapshot?snapshot->hidden:hidden_;
    const bool animation_off=snapshot?snapshot->animation_off:animation_off_;
    const bool speaking=snapshot?snapshot->speaking:speaking_;
    auto* cache=(!snapshot || snapshot->captures)?&saved_texture_:nullptr;
    const auto last=screen_slot_;
    const auto& layer=slots[last];
    const bool draw_last=story_draws_last(slots,hidden,last);
    if (saved_background_ && !saved_.rgb.empty()) output_=saved_;
    else if (!keeps_once_pixels(slots,hidden,last)) std::fill(output_.rgb.begin(),output_.rgb.end(),0);
    for (unsigned i=0;i<last;++i)
        if (!(hidden&(std::uint32_t{1}<<i)))
            draw(output_,slots,i,last,saved_,cache,animation_textures_,animation_off,speaking);
    screen_layer_.reset();
    slot_last_once_before_=layer.effect_state && layer.effect_state->once_drawn;
    if (draw_last) {
        scene_base_=output_;
        if (layer.effect==73) draw_capture_picture(output_,layer);
        else draw(output_,slots,last,last,saved_,cache,animation_textures_,animation_off,speaking);
        if (layer.effect_state) layer.effect_state->once_drawn=slot_last_once_before_;
    } else scene_base_.rgb.clear();
    // Without a final screen effect the plain scene already holds the UI base.
    story_output_=scene_base_.rgb.empty()?output_:scene_base_;
    if (!snapshot && message_backdrop_)
        message_backdrop_(story_output_,!message_plane_ || message_plane_->show_backdrop);
}
void Layers::prepare_story_base(bool rebuild_scene) {
    if (rebuild_scene) {
        rebuild_story_base();
        return;
    }
    // Without a final screen effect the plain scene already holds the UI base.
    story_output_=scene_base_.rgb.empty()?output_:scene_base_;
    if (message_backdrop_)
        message_backdrop_(story_output_,!message_plane_ || message_plane_->show_backdrop);
}
void Layers::compose_story(bool rebuild_scene) {
    if (presented_gpu_pending_) materialize_gpu_pending();
    prepare_story_base(rebuild_scene);
    const auto last=screen_slot_;
    const auto& layer=slots_[last];
    const bool draw_last=story_draws_last(slots_,hidden_,last);
    if (message_plane_ && !message_plane_->rgba.empty()) {
        if (!valid_plane_dimensions(output_,*message_plane_))
            throw std::invalid_argument("Invalid message plane dimensions");
        blend_message_plane(story_output_,message_plane_->rgba.data(),message_plane_->stride);
    }
    if (draw_last && message_draw_screen_slot_) {
        if (layer.effect_state) layer.effect_state->once_drawn=slot_last_once_before_;
        draw(story_output_,slots_,last,last,saved_,&saved_texture_,animation_textures_,animation_off_,speaking_);
    }
    gpu_story_base_=false;
    gpu_scene_unbuilt_=false;
}
std::uint64_t Layers::gpu_texture_token(const std::shared_ptr<const Texture>& texture) {
    if (!texture) return 0;
    const Texture* pointer=texture.get();
    const auto existing=gpu_texture_tokens_.find(pointer);
    if (existing!=gpu_texture_tokens_.end() && existing->second.first.lock()==texture)
        return existing->second.second;
    if (gpu_texture_tokens_.size()>512) {
        for (auto it=gpu_texture_tokens_.begin();it!=gpu_texture_tokens_.end();) {
            if (it->second.first.expired()) it=gpu_texture_tokens_.erase(it);
            else ++it;
        }
    }
    // Process-wide monotonic token: a destroyed Texture's address can be reused
    // by a new object and a rebuilt Layers must never hit a stale cached GPU
    // texture keyed by an old token.
    static std::atomic<std::uint64_t> token_counter{0};
    const auto token=token_counter.fetch_add(1,std::memory_order_relaxed)+1;
    gpu_texture_tokens_[pointer]={texture,token};
    return token;
}
namespace {
std::shared_ptr<const Texture> frame_texture(const Surface& frame) {
    if (!frame.width || !frame.height ||
        frame.rgb.size()!=std::size_t{frame.width}*frame.height*3) return {};
    auto image=std::make_shared<Texture>();
    image->canvas_width=static_cast<int>(frame.width);
    image->canvas_height=static_cast<int>(frame.height);
    image->content={0,0,image->canvas_width,image->canvas_height};
    image->has_mask=false;
    image->pixels.width=frame.width;
    image->pixels.height=frame.height;
    image->pixels.rgba.resize(std::size_t{frame.width}*frame.height*4);
    auto* dest=image->pixels.rgba.data();
    for (std::size_t i=0;i<frame.rgb.size();i+=3,dest+=4) {
        std::copy_n(frame.rgb.data()+i,3,dest);
        dest[3]=255;
    }
    return image;
}
GpuLayerOp opaque_screen(const std::shared_ptr<const Texture>& texture) {
    GpuLayerOp op{};
    op.kind=GpuLayerOp::Picture;
    op.texture=texture;
    op.source=op.destination=op.content=texture->content;
    op.use_alpha=false;
    return op;
}
}
bool Layers::bind_gpu_textures(std::vector<GpuLayerOp>& ops) {
    auto bind=[this](const auto& texture,std::uint64_t& token) {
        if (!texture) return true;
        const auto& pixels=texture->pixels;
        if (!pixels.width || !pixels.height || pixels.width>max_dimension || pixels.height>max_dimension ||
            texture->content.width!=static_cast<int>(pixels.width) ||
            texture->content.height!=static_cast<int>(pixels.height) ||
            pixels.rgba.size()!=std::size_t{pixels.width}*pixels.height*4) return false;
        token=gpu_texture_token(texture);
        return token!=0;
    };
    for (auto& op:ops) {
        if (!bind(op.texture,op.texture_token) || !bind(op.detail_texture,op.detail_token)) return false;
        if (op.kind==GpuLayerOp::Picture && (!op.texture ||
            !gpu_rect_safe(op.source,op.destination,op.content,static_cast<int>(width()),static_cast<int>(height()))))
            return false;
    }
    return true;
}
bool Layers::emit_gpu_wipe(std::vector<GpuLayerOp>& ops) {
    const auto& target=has_overlap_decoration()?overlap_display_:target_;
    if (!wipe_before_) wipe_before_=frame_texture(previous_);
    if (!wipe_after_) wipe_after_=frame_texture(target);
    if (!wipe_before_ || !wipe_after_) return false;
    ops.push_back(opaque_screen(wipe_before_));
    if (overlap_count_==0) return true;
    GpuLayerOp op=opaque_screen(wipe_after_);
    op.kind=GpuLayerOp::Wipe;
    if (!prepare_wipe_data(op.wipe_data,width(),height(),overlap_type_,overlap_count_,overlap_time_)) return false;
    op.color={overlap_type_,static_cast<int>(overlap_count_),static_cast<int>(overlap_time_)};
    ops.push_back(std::move(op));
    return true;
}
bool Layers::emit_gpu_scene_ops(std::vector<GpuLayerOp>& ops,bool& captures) {
    captures=false;
    const auto last=screen_slot_;
    const int canvas_w=static_cast<int>(width()), canvas_h=static_cast<int>(height());
    const auto emit_tint=[&](Color value,int alpha) {
        if (alpha<=0) return;
        GpuLayerOp op{};
        op.kind=GpuLayerOp::Tint;
        op.color={static_cast<std::int32_t>(channel(value[0])),
                  static_cast<std::int32_t>(channel(value[1])),
                  static_cast<std::int32_t>(channel(value[2]))};
        op.alpha=std::min(alpha,255);
        ops.push_back(std::move(op));
    };
    const auto emit_picture=[&](const Layer& l,Rect dst,Rect src,int percent,Color add,bool use_alpha) {
        if (percent<=0 || src.width<=0 || src.height<=0 || dst.width<=0 || dst.height<=0) return true;
        if (!l.texture) return false;
        GpuLayerOp op{};
        op.kind=GpuLayerOp::Picture;
        op.texture=l.texture;
        op.content=l.texture->content;
        op.source=src;
        op.destination=dst;
        op.opacity=std::min(100,percent);
        for (std::size_t c=0;c<3;++c) op.add[c]=std::clamp(add[c],-255,255);
        op.use_alpha=use_alpha;
        ops.push_back(std::move(op));
        return true;
    };
    const auto emit_blur_op=[&](const Layer& l,std::int32_t kind,const Texture& tex,const Rect& dst,
                                int kx,int ky,int flags)->bool {
        if (!gpu_blur_safe(dst,tex.content,canvas_w,canvas_h,kx,ky)) return false;
        const auto token=gpu_texture_token(l.texture);
        if (!token) return false;
        GpuLayerOp op{};
        op.kind=kind;
        op.texture=l.texture;
        op.texture_token=token;
        op.content=tex.content;
        op.destination=dst;
        op.opacity=0;
        op.use_alpha=false;
        op.kernel_x=kx;
        op.kernel_y=ky;
        op.flags=flags;
        ops.push_back(std::move(op));
        return true;
    };
    enum class BlurOutcome { Skip, Emit, Fallback };
    const auto emit_blur_family=[&](const Layer& l)->BlurOutcome {
        if (!l.texture) return BlurOutcome::Skip;
        const auto& tex=*l.texture;
        if (tex.pixels.width==0 || tex.pixels.height==0 ||
            tex.pixels.width>max_dimension || tex.pixels.height>max_dimension ||
            tex.content.width!=static_cast<int>(tex.pixels.width) ||
            tex.content.height!=static_cast<int>(tex.pixels.height) ||
            tex.pixels.rgba.size()!=std::size_t{tex.pixels.width}*tex.pixels.height*4U)
            return BlurOutcome::Fallback;
        if (!l.effect_state) return BlurOutcome::Fallback;
        const auto size=effects::blur_size(l);
        const int kx=size[0],ky=size[1];
        const Rect dst=effects::destination(l);
        if (l.effect==77) {
            const std::int64_t src_x=-static_cast<std::int64_t>(dst.x);
            const std::int64_t src_y=-static_cast<std::int64_t>(dst.y);
            // blur_screen_picture() returns without drawing unless the
            // destination fully covers the canvas inside the texture canvas.
            if (src_x<0 || src_y<0 || src_x+canvas_w>dst.width || src_y+canvas_h>dst.height ||
                src_x+canvas_w>tex.canvas_width || src_y+canvas_h>tex.canvas_height)
                return BlurOutcome::Skip;
            if (kx==1 && ky==1) {
                if (!emit_picture(l,{dst.x,dst.y,dst.width,dst.height},{0,0,dst.width,dst.height},
                                  100,Color{},false))
                    return BlurOutcome::Fallback;
                return BlurOutcome::Emit;
            }
            if (kx>canvas_w || ky>canvas_h) return BlurOutcome::Skip;
            if (!emit_blur_op(l,GpuLayerOp::Blur,tex,dst,kx,ky,0))
                return BlurOutcome::Fallback;
            return BlurOutcome::Emit;
        }
        const bool backgroundFlag=l.effect==126;
        if (kx==1 && ky==1) {
            // normal_picture(alpha = !background): 125 uses the colour-key
            // fallback only when has_mask is false; it needs the texture canvas
            // dimensions, which are exact when the crop is the whole canvas.
            if (!backgroundFlag && !tex.has_mask) {
                if (!(tex.content.x==0 && tex.content.y==0 &&
                      tex.content.width==tex.canvas_width && tex.content.height==tex.canvas_height))
                    return BlurOutcome::Fallback;
            }
            if (dst.x>=canvas_w || dst.y>=canvas_h || dst.width<=0 || dst.height<=0)
                return BlurOutcome::Skip;
            if (!gpu_blur_safe(dst,tex.content,canvas_w,canvas_h,1,1) ||
                !gpu_rect_safe({0,0,dst.width,dst.height},dst,tex.content,canvas_w,canvas_h))
                return BlurOutcome::Fallback;
            const int flags=backgroundFlag?1:0;
            if (!emit_blur_op(l,GpuLayerOp::BlurMask,tex,dst,1,1,flags))
                return BlurOutcome::Fallback;
            return BlurOutcome::Emit;
        }
        if (!backgroundFlag && !tex.has_mask) return BlurOutcome::Skip;
        // blur_character() clamps the crop with the texture canvas dimensions;
        // the op only carries content, so require the crop inside that canvas.
        if (tex.content.x<0 || tex.content.y<0 ||
            static_cast<std::int64_t>(tex.content.x)+tex.content.width>tex.canvas_width ||
            static_cast<std::int64_t>(tex.content.y)+tex.content.height>tex.canvas_height)
            return BlurOutcome::Fallback;
        const int clip_left=std::max(0,tex.content.x);
        const int clip_top=std::max(0,tex.content.y);
        const int clip_right=static_cast<int>(std::min<std::int64_t>({tex.canvas_width,
            static_cast<std::int64_t>(dst.width),static_cast<std::int64_t>(tex.content.x)+tex.content.width}));
        const int clip_bottom=static_cast<int>(std::min<std::int64_t>({tex.canvas_height,
            static_cast<std::int64_t>(dst.height),static_cast<std::int64_t>(tex.content.y)+tex.content.height}));
        if (clip_left>=clip_right || clip_top>=clip_bottom) return BlurOutcome::Skip;
        const int xl=kx/2,xr=kx-xl,yt=ky/2,yb=ky-yt;
        const int left=static_cast<int>(std::clamp<std::int64_t>(
            static_cast<std::int64_t>(dst.x)+clip_left-xl,0,canvas_w));
        const int right=static_cast<int>(std::clamp<std::int64_t>(
            static_cast<std::int64_t>(dst.x)+clip_right+xr,0,canvas_w));
        const int top=static_cast<int>(std::clamp<std::int64_t>(
            static_cast<std::int64_t>(dst.y)+clip_top-yt,0,canvas_h));
        const int bottom=static_cast<int>(std::clamp<std::int64_t>(
            static_cast<std::int64_t>(dst.y)+clip_bottom+yb,0,canvas_h));
        if (left>=right || top>=bottom) return BlurOutcome::Skip;
        const bool repeat_bottom=!backgroundFlag && arg(l,8,0)!=0 && clip_bottom>1;
        const int flags=(backgroundFlag?1:0)|(repeat_bottom?2:0);
        if (!emit_blur_op(l,GpuLayerOp::BlurMask,tex,dst,kx,ky,flags))
            return BlurOutcome::Fallback;
        return BlurOutcome::Emit;
    };
    if (saved_background_ && !saved_.rgb.empty()) {
        if (!saved_texture_) saved_texture_=frame_texture(saved_);
        if (!saved_texture_) return false;
        ops.push_back(opaque_screen(saved_texture_));
    } else if (keeps_once_pixels(slots_,hidden_,last)) {
        auto retained=frame_texture(output_);
        if (!retained) return false;
        ops.push_back(opaque_screen(retained));
    }
    for (unsigned i=0;i<=last;++i) {
        if (i==last) {
            if (message_plane_active_) {
                ops.insert(ops.end(),backdrop_ops_.begin(),backdrop_ops_.end());
                if (!message_draw_screen_slot_ || !story_draws_last(slots_,hidden_,last)) break;
                if (message_plane_ && !message_plane_->rgba.empty()) {
                    GpuLayerOp plane{};
                    plane.kind=GpuLayerOp::Message;
                    ops.push_back(std::move(plane));
                }
            }
        }
        if (hidden_&(std::uint32_t{1}<<i)) continue;
        const auto& l=slots_[i];
        if (!l.enabled || l.effect==66) continue;
        const bool background=i<4 || i+1==last;
        // Phase 8 blur family (77/125/126) maps to PICTURE/BLUR/BLUR_MASK ops.
        if (l.effect==77 || l.effect==125 || l.effect==126) {
            const auto outcome=emit_blur_family(l);
            if (outcome==BlurOutcome::Fallback) return false;
            continue;
        }
        // An op referencing GET later in this same pass requires the exact
        // intermediate buffer. Never bind a previous frame in its place.
        if (reads_capture(l)) {
            if (captures) return false;
            if (!saved_.rgb.empty() && !saved_texture_) {
                saved_texture_=frame_texture(saved_);
                if (!saved_texture_) return false;
            }
        }
        if (effects::known(l.effect)) {
            if (!effects::emit_gpu(ops,slots_,i,canvas_w,canvas_h,background,animation_textures_,
                                   animation_off_,speaking_,saved_texture_)) return false;
            continue;
        }
        if (l.effect==73) {
            captures=true;
            if (l.texture) {
                Rect dst=effects::destination(l),src=l.source;
                dst.width=src.width=std::min(src.width,dst.width);
                dst.height=src.height=std::min(src.height,dst.height);
                if (!emit_picture(l,dst,src,100,{},!l.opaque)) return false;
            }
            continue;
        }
        if (l.effect==54 || (l.effect==2 && !l.texture && !(reads_capture(l) && saved_texture_))) {
            emit_tint(color(l,1),255);
            continue;
        }
        if (l.effect==2 && reads_capture(l) && saved_texture_) {
            ops.push_back(opaque_screen(saved_texture_));
            continue;
        }
        if (l.effect==10 || l.effect==11 || l.effect==17) {
            if (l.texture) {
                auto src=l.source;
                const auto dst=effects::destination(l);
                src.width=std::min(src.width,dst.width);
                src.height=std::min(src.height,dst.height);
                if (!emit_picture(l,{dst.x,dst.y,src.width,src.height},src,100,Color{},!background&&!l.opaque))
                    return false;
            }
            const int duration=duration_of(l);
            if (l.effect==17) {
                const auto on=std::max(0,arg(l,1,1)), off=std::max(0,arg(l,2,on));
                const auto period=std::max<std::int64_t>(1,std::int64_t{on}+off);
                if (l.count>=static_cast<unsigned>(duration) || l.count%period<on)
                    emit_tint(color(l,3,255),255);
            } else {
                const double f=curve(l.count,duration,arg(l,4),arg(l,5));
                emit_tint(color(l,1),extent(255*(l.effect==10 ? 1-f : f)));
            }
            continue;
        }
        if (!known(l.effect) || !draw_basic(l,output_,background,
            [&](Rect dst,Rect src,int opacity,Color add,bool alpha) {
                return emit_picture(l,dst,src,opacity,add,alpha);
            },
            [&](int x,int y,Color fill,bool flag) {
                GpuLayerOp op{};
                op.kind=GpuLayerOp::Effect;
                op.flags=100;
                op.destination={x,y,0,0};
                op.color=fill;
                op.alpha=flag?1:0;
                ops.push_back(std::move(op));
                return true;
            })) return false;
    }
    return true;
}
Layers::GpuStoryView Layers::prepare_gpu_story(bool allow_scene_gpu,bool allow_plain) {
    GpuStoryView view{};
    gpu_staged_scene_.reset();
    gpu_staged_wipe_=false;
    if (!message_plane_active_ && !allow_plain) return view;
    if (overlapping()) {
        if (!allow_scene_gpu || message_plane_active_) return view;
        gpu_wipe_ops_.clear();
        if (!emit_gpu_wipe(gpu_wipe_ops_) || !bind_gpu_textures(gpu_wipe_ops_)) return view;
        gpu_staged_wipe_=true;
        view.scene=&output_;
        view.scene_ops=gpu_wipe_ops_.data();
        view.scene_op_count=static_cast<std::uint32_t>(gpu_wipe_ops_.size());
        view.scene_gpu=view.eligible=true;
        return view;
    }
    if (has_overlap_decoration() || (!message_plane_active_ && capture_screen_layer_)) return view;
    if (message_plane_) {
        const auto& plane=*message_plane_;
        if (!plane.rgba.empty() && (!valid_plane_dimensions(output_,plane) ||
            plane.stride!=std::size_t{width()}*4 || plane.rgba.size()!=std::size_t{height()}*plane.stride))
            return view;
        if (!plane.floating_rgba.empty() &&
            plane.floating_rgba.size()!=std::size_t{width()}*height()*4)
            return view;
    }
    const bool scene_ok=allow_scene_gpu && (!message_backdrop_ || !backdrop_ops_.empty());
    const bool draw_last=story_draws_last(slots_,hidden_,screen_slot_) && message_draw_screen_slot_;
    view.plane=message_plane_.get();
    view.plane_revision=message_revision_;
    // For progressive text only the plane changes. Never rebuild the previous
    // scene on the CPU just to replace it with another successful GPU frame.
    const bool has_text=message_plane_ && !message_plane_->rgba.empty();
    const bool reusable=scene_ok && !dirty_ && !output_changed_ && gpu_pending_scene_ &&
        !message_backdrop_ && !gpu_pending_scene_->backdrop &&
        gpu_pending_scene_->draw_last==draw_last &&
        (!draw_last || has_text==gpu_pending_scene_->has_text);
    // Changing the UI must not re-run a one-shot draw or feed a new GET
    // buffer into older layers. If the pass layout changed, use the already
    // composed lower plane (including a restored snapshot) for this update.
    const bool retain_base=!dirty_ && (presented_gpu_pending_ || !story_output_.rgb.empty()) &&
        (saved_background_ || std::any_of(slots_.begin(),slots_.begin()+layer_count(),
            [](const Layer& l) {return l.enabled && (l.effect==75 || reads_capture(l));}));
    if (reusable) {
        gpu_staged_scene_=gpu_pending_scene_;
    } else if (scene_ok && !retain_base) {
        if (presented_gpu_pending_ && ((gpu_pending_scene_ && gpu_pending_scene_->captures) ||
            (!saved_background_ && keeps_once_pixels(slots_,hidden_,screen_slot_))))
            materialize_gpu_pending();
        std::vector<GpuLayerOp> ops;
        bool captures=false;
        if (emit_gpu_scene_ops(ops,captures) && bind_gpu_textures(ops)) {
            auto snapshot=std::make_shared<GpuScene>();
            snapshot->captures=captures;
            snapshot->slots=slots_;
            for (auto& layer:snapshot->slots) {
                if (layer.effect_state)
                    layer.effect_state=std::make_shared<effects::State>(*layer.effect_state);
            }
            snapshot->hidden=hidden_;
            snapshot->animation_off=animation_off_;
            snapshot->speaking=speaking_;
            snapshot->draw_last=draw_last;
            snapshot->backdrop=message_backdrop_;
            snapshot->has_text=has_text;
            snapshot->ops=std::move(ops);
            gpu_staged_scene_=std::move(snapshot);
        }
    }
    if (gpu_staged_scene_) {
        view.scene=&output_; // dimensions only, no pixel read on this path
        view.scene_ops=gpu_staged_scene_->ops.data();
        view.scene_op_count=static_cast<std::uint32_t>(gpu_staged_scene_->ops.size());
        view.scene_gpu=view.eligible=true;
        return view;
    }
    // Unsupported operations keep the CPU reference path. A screen slot
    // following the message cannot be baked into a pre-message base.
    if (!message_plane_active_ || draw_last) return view;
    if (!presented_gpu_pending_ || !gpu_story_base_ || dirty_ || story_dirty_ ||
        output_changed_ || story_output_.rgb.empty()) {
        if (presented_gpu_pending_) materialize_gpu_pending();
        prepare_story_base(dirty_ || story_output_.rgb.empty());
        gpu_pending_plane_=message_plane_;
        gpu_story_base_=true;
        dirty_=story_dirty_=output_changed_=false;
    }
    has_rendered_=true;
    view.scene=&story_output_;
    view.eligible=true;
    return view;
}

void Layers::draw_gpu_snapshot(GpuScene& scene,const MessagePlane* plane) {
    const auto last=screen_slot_;
    if (scene.base_ready) {
        story_output_=scene_base_.rgb.empty()?output_:scene_base_;
        const auto& state=scene.slots[last].effect_state;
        if (state) state->once_drawn=slot_last_once_before_;
    } else {
        rebuild_story_base(&scene);
        scene.base_ready=true;
    }
    if (scene.backdrop) scene.backdrop(story_output_,!plane || plane->show_backdrop);
    if (plane && !plane->rgba.empty())
        blend_message_plane(story_output_,plane->rgba.data(),plane->stride);
    if (scene.draw_last)
        draw(story_output_,scene.slots,last,last,saved_,scene.captures?&saved_texture_:nullptr,
             animation_textures_,scene.animation_off,scene.speaking);
}

void Layers::materialize_gpu_pending() noexcept {
    if (!presented_gpu_pending_) return;
    presented_gpu_pending_=false;
    const auto& scene=gpu_pending_scene_;
    auto plane=std::move(gpu_pending_plane_);
    gpu_scene_unbuilt_=false;
    gpu_story_base_=false;
    try {
        if (gpu_wipe_pending_) {
            gpu_wipe_pending_=false;
            draw_wipe(output_,previous_,has_overlap_decoration()?overlap_display_:target_,
                      overlap_type_,gpu_wipe_count_,overlap_time_);
            presented_=output_;
            return;
        }
        if (scene) draw_gpu_snapshot(*scene,plane.get());
        else if (plane && !plane->rgba.empty() && valid_plane_dimensions(output_,*plane))
            blend_message_plane(story_output_,plane->rgba.data(),plane->stride);
        if (keep_presented_scene_) presented_scene_=output_;
        presented_=story_output_;
    } catch (...) {
        gpu_pending_scene_.reset();
        presented_scene_.rgb.clear();
        presented_.rgb.clear();
        dirty_=true;
    }
}
void Layers::finalize_gpu_story_base() {
    if (message_plane_ && !message_plane_->rgba.empty()) {
        if (!valid_plane_dimensions(output_,*message_plane_))
            throw std::invalid_argument("Invalid message plane dimensions");
        blend_message_plane(story_output_,message_plane_->rgba.data(),message_plane_->stride);
    }
    // Eligible GPU prepares never require the post-plane last-slot draw.
    dirty_=false;
    story_dirty_=false;
    gpu_story_base_=false;
}
void Layers::after_present_gpu(bool keep_scene) {
    keep_presented_scene_=keep_scene;
    presented_scene_.rgb.clear();
    has_rendered_=true;
    gpu_pending_scene_=std::move(gpu_staged_scene_);
    if (gpu_pending_scene_) {
        // Effect 75 consumes its first draw only once the swap succeeded.
        // Keep the pre-commit state in the immutable scene used for readback.
        const auto end=screen_slot_+static_cast<unsigned>(gpu_pending_scene_->draw_last);
        for (unsigned i=0;i<end;++i) {
            const auto& slot=slots_[i];
            if (slot.enabled && slot.effect==75 && slot.effect_state && !(hidden_&(std::uint32_t{1}<<i)))
                slot.effect_state->once_drawn=true;
        }
    }
    gpu_wipe_pending_=gpu_staged_wipe_;
    gpu_staged_wipe_=false;
    gpu_wipe_count_=overlap_count_;
    gpu_scene_unbuilt_=static_cast<bool>(gpu_pending_scene_);
    gpu_story_base_=!gpu_scene_unbuilt_ && !gpu_wipe_pending_;
    gpu_pending_plane_=message_plane_;
    screen_layer_.reset();
    dirty_=story_dirty_=output_changed_=false;
    presented_.width=width();
    presented_.height=height();
    presented_.rgb.clear();
    presented_gpu_pending_=true;
    last_decorated_endpoint_={};
}

void Layers::compose(Surface& out,const OverlapDecoration& decorate) {
    if (presented_gpu_pending_) materialize_gpu_pending();
    const auto last=screen_slot_;
    if (saved_background_ && !saved_.rgb.empty()) out=saved_;
    else if (keeps_once_pixels(slots_,hidden_,last)) {
        if (&out!=&output_) out=output_;
    } else if (out.width!=output_.width || out.height!=output_.height)
        out={output_.width,output_.height,std::vector<Byte>(output_.rgb.size())};
    else std::fill(out.rgb.begin(),out.rgb.end(),0);
    for (unsigned i=0;i<last;++i)
        if (!(hidden_&(std::uint32_t{1}<<i))) draw(out,slots_,i,last,saved_,&saved_texture_,animation_textures_,animation_off_,speaking_);
    if (&out==&output_) {
        gpu_pending_scene_.reset();
        screen_layer_.reset();
        scene_base_.rgb.clear();
        story_output_.rgb.clear();
        gpu_story_base_=false;
        gpu_scene_unbuilt_=false;
    }
    if (decorate) {
        // Keep a plain endpoint for resuming the script. The wipe shows the PC
        // target with its message window below the final screen effect.
        overlap_display_=out;
        decorate(overlap_display_);
        if (hidden_&(std::uint32_t{1}<<last)) return;
        const auto& layer=slots_[last];
        auto* once=layer.effect==75 ? layer.effect_state.get() : nullptr;
        const bool was_drawn=once && once->once_drawn;
        if (layer.effect!=73) draw(out,slots_,last,last,saved_,&saved_texture_,animation_textures_,animation_off_,speaking_);
        if (once) once->once_drawn=was_drawn;
        draw(overlap_display_,slots_,last,last,saved_,&saved_texture_,animation_textures_,animation_off_,speaking_);
        return;
    }
    const bool draw_last=!(hidden_&(std::uint32_t{1}<<last));
    if (!capture_screen_layer_ || &out!=&output_ || !screen_layer_active()) {
        if (draw_last) draw(out,slots_,last,last,saved_,&saved_texture_,animation_textures_,animation_off_,speaking_);
        return;
    }

    std::unique_ptr<ScreenLayerFrame> frame;
    TextureReader animation;
    try {
        frame=std::make_unique<ScreenLayerFrame>();
        frame->scene_=out;
        if (screen_backdrop_) {
            frame->decorated_scene_=out;
            screen_backdrop_(frame->decorated_scene_);
        }
        frame->saved_=saved_;
        frame->slots_=slots_;
        frame->screen_slot_=last;
        frame->draw_last_=draw_last;
        // The effect can reference other slots' art and rectangles. Its own
        // animation state is the only one it reads or writes during drawing.
        for (unsigned slot=0;slot<last;++slot) frame->slots_[slot].effect_state.reset();
        if (slots_[last].effect_state)
            frame->slots_[last].effect_state=std::make_shared<effects::State>(*slots_[last].effect_state);
        frame->animation_off_=animation_off_;
        frame->speaking_=speaking_;
        if (animation_textures_) animation=[this,&frame](const std::string& name) {
            auto texture=animation_textures_(name);
            if (frame) try { frame->animation_.emplace_back(name,texture); }
            catch (const std::bad_alloc&) { frame.reset(); }
            return texture;
        };
    } catch (const std::bad_alloc&) {
        if (draw_last) draw(out,slots_,last,last,saved_,&saved_texture_,animation_textures_,animation_off_,speaking_);
        return;
    }
    // GET uses the actual host message plane. Do not replace the buffer that
    // the earlier script layers just consumed with this provisional scene.
    if (frame->captures_screen()) draw_capture_picture(out,slots_[last]);
    else if (draw_last) draw(out,slots_,last,last,saved_,&saved_texture_,animation,animation_off_,speaking_);
    screen_layer_=std::move(frame);
}
unsigned Layers::chart_layer_mask(unsigned center) const noexcept {
    if (center>=slots_.size() || overlapping()) return 0;
    const auto ranges=chart_ranges(center);
    unsigned mask=0;
    for (unsigned group=0;group<ranges.size();++group) {
        const auto [first,last]=ranges[group];
        // PrintBackScriptLayers uses PrintLayers without an eye check or clear.
        if (first<last && std::any_of(slots_.begin()+first,slots_.begin()+last,chart_layer))
            mask|=1U<<group;
    }
    return mask;
}
bool Layers::chart_needs_composite(unsigned center) const noexcept {
    if (center>=slots_.size() || overlapping()) return false;
    for (const auto& [first,last]:chart_ranges(center))
        if (first<last && std::any_of(slots_.begin()+first,slots_.begin()+last,chart_composite_layer)) return true;
    return false;
}
unsigned Layers::draw_chart_layers(unsigned center,const std::array<ChartLayerTarget,3>& targets,ChartLayerScratch& scratch,
                                   unsigned raster_width,unsigned raster_height) {
    const auto mask=chart_layer_mask(center);
    if (!mask) return 0;
    if (presented_gpu_pending_) materialize_gpu_pending();
    if (chart_needs_composite(center)) throw std::logic_error("Chart effects require the composed backdrop");
    const auto w=raster_width ? raster_width : width(),h=raster_height ? raster_height : height();
    if (w>width() || h>height()) throw std::invalid_argument("Invalid chart raster size");
    const auto row_bytes=std::size_t{w}*4;
    for (unsigned group=0;group<targets.size();++group) {
        if ((mask&(1U<<group)) && !chart_extent(targets[group],row_bytes,h))
            throw std::invalid_argument("Invalid chart layer target extent");
    }
    auto& matte=scratch.frame;
    matte.width=width();matte.height=height();matte.rgb.resize(output_.rgb.size());
    const auto columns=chart_columns(width(),w,3);
    const auto ranges=chart_ranges(center);
    bool once_changed=false;
    for (unsigned group=0;group<ranges.size();++group) {
        if (!(mask&(1U<<group))) continue;
        const auto [first,last]=ranges[group];
        const auto& target=targets[group];
        std::array<bool,32> once_drawn{};
        // Reuse one logical-size surface for both mattes. Only the sampled
        // black RGB is retained in the destination while the white matte draws.
        for (const auto white:{false,true}) {
            std::fill(matte.rgb.begin(),matte.rgb.end(),white ? Byte{255} : Byte{0});
            for (unsigned slot=first;slot<last;++slot) {
                const auto& layer=slots_[slot];
                if (!chart_layer(layer)) continue;
                auto* once=layer.effect==75 ? layer.effect_state.get() : nullptr;
                if (once) {
                    if (white) once->once_drawn=once_drawn[slot];
                    else once_drawn[slot]=once->once_drawn;
                }
                draw(matte,slots_,slot,screen_slot_,saved_,&saved_texture_,animation_textures_,animation_off_,speaking_,true);
                once_changed|=white && once && once->once_drawn!=once_drawn[slot];
            }
            for (unsigned y=0;y<h;++y) {
                const auto* row=matte.rgb.data()+chart_sample(y,height(),h)*width()*3;
                auto* pixel=target.pixels+static_cast<std::size_t>(y)*target.stride;
                for (const auto offset:columns) {
                    const auto* color=row+offset;
                    if (white) {
                        // Reconstruct coverage with the renderer's integer rounding.
                        const auto remaining=std::min({color[0]-pixel[0],color[1]-pixel[1],color[2]-pixel[2]});
                        pixel[3]=static_cast<Byte>(255-std::max(0,remaining));
                    } else std::copy_n(color,3,pixel);
                    pixel+=4;
                }
            }
        }
    }
    if (once_changed) ++revision_;
    return mask;
}
bool Layers::draw_chart_composite(unsigned center,ChartLayerSource base,ChartLayerSource center_plane,
                                  ChartLayerSource content,ChartLayerTarget target,ChartLayerScratch& scratch,
                                  unsigned raster_width,unsigned raster_height) {
    if (!chart_needs_composite(center)) return false;
    if (presented_gpu_pending_) materialize_gpu_pending();
    const auto w=raster_width ? raster_width : width(),h=raster_height ? raster_height : height();
    if (w>width() || h>height()) throw std::invalid_argument("Invalid chart raster size");
    const auto row_bytes=std::size_t{w}*4;
    if (!chart_extent(base,row_bytes,h) || !chart_extent(target,row_bytes,h) ||
        (center_plane.pixels && !chart_extent(center_plane,row_bytes,h)) ||
        (content.pixels && !chart_extent(content,row_bytes,h)))
        throw std::invalid_argument("Invalid chart composition extent");

    auto& out=scratch.frame;
    out.width=width();out.height=height();out.rgb.resize(output_.rgb.size());
    const auto input_columns=chart_columns(w,width(),4);
    chart_over(out,base,input_columns,h,true);

    bool state_changed=false;
    const auto ranges=chart_ranges(center);
    for (unsigned group=0;group<ranges.size();++group) {
        const auto [first,last]=ranges[group];
        for (unsigned slot=first;slot<last;++slot) {
            const auto& layer=slots_[slot];
            if (!chart_layer(layer)) continue;
            auto* once=layer.effect==75 ? layer.effect_state.get() : nullptr;
            const bool was_drawn=once && once->once_drawn;
            state_changed|=layer.effect==73 && saved_.rgb!=out.rgb;
            draw(out,slots_,slot,screen_slot_,saved_,&saved_texture_,animation_textures_,animation_off_,speaking_,true);
            state_changed|=once && once->once_drawn!=was_drawn;
        }
        if (group==0) chart_over(out,center_plane,input_columns,h);
        else if (group==1) chart_over(out,content,input_columns,h);
    }
    if (state_changed) invalidate();
    const auto output_columns=chart_columns(width(),w,3);
    for (unsigned y=0;y<h;++y) {
        const auto* row=out.rgb.data()+chart_sample(y,height(),h)*width()*3;
        auto* pixel=target.pixels+static_cast<std::size_t>(y)*target.stride;
        for (const auto offset:output_columns) {
            std::copy_n(row+offset,3,pixel);
            pixel[3]=255;
            pixel+=4;
        }
    }
    return true;
}
void Layers::saved_screen(Surface frame,bool background) {
    commit_screen_capture(std::move(frame));
    if (presented_gpu_pending_) materialize_gpu_pending();
    saved_background_=background;
    scene_base_={};
    story_output_={};
    gpu_story_base_=false;
    gpu_scene_unbuilt_=false;
    gpu_wipe_ops_.clear();
    gpu_pending_scene_.reset(); gpu_staged_scene_.reset();
    invalidate();
}
void Layers::commit_screen_capture(Surface frame) {
    if (frame.width!=output_.width || frame.height!=output_.height || frame.rgb.size()!=output_.rgb.size())
        throw std::invalid_argument("Saved screen dimensions differ from the game canvas");
    if (presented_gpu_pending_) materialize_gpu_pending();
    saved_texture_.reset();
    bool used=saved_background_;
    for (unsigned i=0;!used && i<layer_count();++i)
        used=slots_[i].enabled && !(hidden_&(std::uint32_t{1}<<i)) && reads_capture(slots_[i]);
    if (used && frame.rgb!=saved_.rgb) invalidate();
    saved_=std::move(frame);
}
void Layers::advance(std::uint32_t frames,Point cursor) {
    if (!frames) return;
    if (overlapping()) {
        overlap_count_+=std::min(frames,overlap_time_-overlap_count_);
        if (overlap_count_==overlap_time_) finish_overlap();
        else invalidate();
        return;
    }
    for (unsigned slot=0;slot<layer_count();++slot) {
        auto& l=slots_[slot];
        if (!l.enabled) continue;
        if (effects::known(l.effect)) {
            const auto length=effects::duration(l);
            for (std::uint32_t i=0;i<frames;++i) {
                if (l.count>=length && (l.effect!=94 || l.parameters[3]==0) && !effects::continuous(l.effect)) break;
                if (l.count<length) ++l.count;
                const bool reached=l.count>=length;
                effects::advance(l,static_cast<int>(output_.width),static_cast<int>(output_.height),cursor);
                if (reached) l.from=l.to;
                invalidate();
            }
            if (l.count>=length) l.from=l.to;
            continue;
        }
        const auto length=static_cast<unsigned>(duration_of(l));
        const auto previous=l.count;
        l.count+=std::min(frames,length-std::min(length,l.count));
        if (l.count==previous) continue;
        if (animated(l.effect) || l.from.x!=l.to.x || l.from.y!=l.to.y ||
            l.from.width!=l.to.width || l.from.height!=l.to.height || l.effect==2) invalidate();
        if (l.count==length) {
            if (l.effect==52 || l.effect==100 || l.effect==10) {
                l.from=l.to; l.effect=0; l.enabled=static_cast<bool>(l.texture);
            } else if (l.effect==11 || l.effect==17) {
                const auto c=l.effect==11 ? color(l,1) : color(l,3,255);
                l.effect=54; l.parameters={0,c[0],c[1],c[2]};
            }
        }
    }
}
void Layers::prepare_overlap(const OverlapCapture& capture) {
    if (presented_gpu_pending_) materialize_gpu_pending();
    wipe_before_.reset();
    // PREPAREOVERRAP captures the outgoing frame before pending layer changes
    // are drawn. When explicit present tracking is active, previous_ comes
    // strictly from the last actually presented frame (S_clean).
    const auto& scene=!has_rendered_ && saved_background_ && !saved_.rgb.empty() ? saved_ : output_;
    const auto& endpoint=!overlapping() && has_overlap_decoration() && !output_changed_
        ? overlap_display_ : last_decorated_endpoint_;
    if (!capture || scene.rgb.empty()) {
        if (!presented_.rgb.empty()) {
            previous_=presented_;
            return;
        }
        previous_=endpoint.rgb.empty() ? scene : endpoint;
        return;
    }
    previous_=scene;
    if (!capture(previous_)) {
        if (!presented_.rgb.empty()) previous_=presented_;
        else if (!endpoint.rgb.empty()) previous_=endpoint;
        else previous_=scene;
    }
}
bool Layers::start_overlap(std::uint32_t frames,int type,const OverlapDecoration& decorate,
                           const OverlapCapture& capture) {
    if (presented_gpu_pending_) materialize_gpu_pending();
    if (frames && previous_.rgb.empty()) prepare_overlap(capture);
    wipe_before_.reset(); wipe_after_.reset();
    last_decorated_endpoint_={};
    overlap_display_={};
    compose(target_,decorate); overlap_time_=frames; overlap_count_=0; invalidate();
    const bool supported=supports_wipe(type);
    overlap_type_=supported?type:0;
    if (!frames) finish_overlap();
    return supported;
}
void Layers::finish_overlap() {
    if (presented_gpu_pending_) materialize_gpu_pending();
    if (!target_.rgb.empty()) { output_=std::move(target_); output_changed_=true; }
    scene_base_={}; story_output_={}; gpu_story_base_=false; gpu_scene_unbuilt_=false;
    gpu_wipe_ops_.clear(); gpu_pending_scene_.reset(); gpu_staged_scene_.reset();
    wipe_before_.reset(); wipe_after_.reset();
    previous_={}; target_={}; overlap_time_=overlap_count_=0; overlap_type_=0; dirty_=false; ++revision_;
}
void Layers::resume_overlap_scene() {
    if (!overlapping() && has_overlap_decoration()) {
        if (!output_changed_) last_decorated_endpoint_=std::move(overlap_display_);
        overlap_display_={};
        output_changed_=true;
    }
}
bool Layers::overlapping() const noexcept { return overlap_time_!=0; }

void Layers::save_snapshot(nnn::snapshot::Writer& out,bool decorated_overlap) const {
    if (presented_gpu_pending_) const_cast<Layers*>(this)->materialize_gpu_pending();
    if (gpu_scene_unbuilt_) {
        // Defensive: a GPU-scene frame whose CPU bitmap was never built (or
        // whose pending frame was already consumed). Rebuild the current frame
        // so the serialized flags/pixels match the software path.
        auto* self=const_cast<Layers*>(this);
        self->compose_story(true);
        self->dirty_=false;
        self->story_dirty_=false;
    }
    const bool rebuild_wipe=overlapping() && decorated_overlap;
    out(overlap_time_,overlap_count_,hidden_,dirty_ || rebuild_wipe,output_changed_,saved_background_);
    out(overlap_type_);
    // A stable frame is a cache of the layer composition. A prepared overlap
    // may still have a previous frame, even before overlap_time_ becomes nonzero.
    const bool one_shot_picture=!dirty_ && std::any_of(slots_.begin(),slots_.end(),[](const Layer& layer){
        return layer.enabled && layer.effect==75 && layer.effect_state && layer.effect_state->once_drawn;
    });
    const bool retained_once_base=!saved_background_ && keeps_once_pixels(slots_,hidden_,screen_slot_);
    if (!rebuild_wipe && (overlapping() || decorated_overlap || one_shot_picture || retained_once_base)) surface_fields(out,output_);
    else out(output_.width,output_.height,std::vector<Byte>{});
    for (const auto* s:{&previous_,&target_,&saved_}) surface_fields(out,*s);
    for (const auto& l:slots_) {
        const auto identity=l.texture?(l.texture->asset_id.empty()?l.texture->name:l.texture->asset_id):std::string{};
        out(identity,l.parameters,l.count,l.effect,l.enabled,l.effect_state!=nullptr);
        out(l.opaque);
        rectangle_fields(out,l.source);rectangle_fields(out,l.from);rectangle_fields(out,l.to);
        if (l.effect_state) {
            effect_fields(out,*l.effect_state,true,true);
            if (l.effect==97) out(l.effect_state->condensation);
        }
    }
    if (decorated_overlap) surface_fields(out,overlap_display_);
}
unsigned Layers::inspect_snapshot(nnn::snapshot::Reader& in,bool compact_output,bool typed_overlap,
                                  bool opacity_field,bool once_state,bool particle_state,bool decorated_overlap) {
    Layers state;
    state.load_snapshot(in,{},compact_output,typed_overlap,opacity_field,once_state,particle_state,decorated_overlap);
    return state.overlap_remaining();
}

void Layers::load_snapshot(nnn::snapshot::Reader& in,const std::function<std::shared_ptr<const Texture>(const std::string&)>& texture,
                           bool compact_output,bool typed_overlap,bool opacity_field,bool once_state,bool particle_state,bool decorated_overlap) {
    using nnn::snapshot::invalid;
    const bool inspect=!texture;
    if (!inspect && presented_gpu_pending_) materialize_gpu_pending();
    if (!inspect) {
        presented_scene_={}; keep_presented_scene_=false;
        saved_texture_.reset(); wipe_before_.reset(); wipe_after_.reset();
        gpu_wipe_pending_=gpu_staged_wipe_=false;
    }
    auto width=output_.width,height=output_.height;
    auto bytes=output_.rgb.size();
    in(overlap_time_,overlap_count_,hidden_,dirty_,output_changed_,saved_background_);
    overlap_type_=0;
    if (typed_overlap) in(overlap_type_);
    if (!supports_wipe(overlap_type_) || (!overlapping() && overlap_type_)) invalid("Invalid snapshot wipe type");
    Surface rendered;
    const auto read_surface=[&](Surface& surface,bool primary,bool optional) {
        in(surface.width,surface.height);
        if (inspect && primary) {
            width=surface.width;
            height=surface.height;
            if (!width || !height || width>max_dimension || height>max_dimension ||
                static_cast<std::uint64_t>(width)*height>max_pixels)
                invalid("Invalid snapshot canvas size");
            bytes=static_cast<std::size_t>(width)*height*3;
        }
        const auto length=in.size(nnn::snapshot::max_bytes);
        if (!inspect && !length) surface.rgb.clear();
        if (!length && optional && !surface.width && !surface.height) return false;
        const bool cached=primary && compact_output && (!overlapping() || decorated_overlap) && !length;
        if (surface.width!=width || surface.height!=height || (!cached && length!=bytes))
            invalid("Invalid snapshot surface dimensions");
        const auto* rgb=in.raw(length);
        if (!inspect && length) surface.rgb.assign(rgb,rgb+length);
        return length!=0;
    };
    read_surface(rendered,true,false);
    const bool previous_present=read_surface(previous_,false,true);
    const bool target_present=read_surface(target_,false,true);
    read_surface(saved_,false,true);
    if ((overlap_time_ && (overlap_count_>=overlap_time_ || !previous_present || !target_present)) ||
        (!overlap_time_ && overlap_count_)) invalid("Invalid snapshot overlap");
    for (unsigned slot=0;slot<slots_.size();++slot) {
        auto& l=slots_[slot];
        std::string name;bool state=false;
        in(name,l.parameters,l.count,l.effect,l.enabled,state);
        if (opacity_field) in(l.opaque);
        rectangle_fields(in,l.source);rectangle_fields(in,l.from);rectangle_fields(in,l.to);
        const bool old_fallback=effects::known(l.effect) && !effects::known_v5(l.effect) && !state;
        if (name.size()>Texture::max_asset_id_bytes || name.find('\0')!=std::string::npos || l.parameters.size()>4096 ||
            (effects::known(l.effect) && !old_fallback && (!state || l.parameters.size()<36))) invalid("Invalid snapshot layer");
        if (!inspect && !name.empty()) {
            l.texture=texture(name);
            if (!l.texture) invalid("Snapshot texture is unavailable");
        }
        if (state) {
            l.effect_state=std::make_shared<effects::State>();
            effect_fields(in,*l.effect_state,once_state,particle_state);
            const auto& effect=*l.effect_state;
            if ((!effect.raster.empty() && effect.raster.size()!=height) ||
                (!effect.noise.empty() && effect.noise.size()!=static_cast<std::size_t>(width)*height/16))
                invalid("Invalid snapshot effect canvas");
            if (particle_state && l.effect==97) {
                const auto area=l.texture && l.texture->has_mask?
                    static_cast<std::uint64_t>(l.texture->pixels.width)*l.texture->pixels.height:0;
                const auto maximum=inspect && !name.empty() ? max_pixels : std::min(area,max_pixels);
                const auto size=in.size(static_cast<std::size_t>(maximum));
                if (size) {
                    if (!inspect && size!=area) invalid("Invalid condensation mask dimensions");
                    const auto* bytes=in.raw(size);
                    if (!inspect) l.effect_state->condensation.assign(bytes,bytes+size);
                }
            }
        } else if (old_fallback && !inspect) {
            const auto count=l.count;
            effects::configure(l,slot,static_cast<int>(width),static_cast<int>(height));
            l.count=count;
        }
        if (!inspect && !effects::known(l.effect)) configure_basic(l,static_cast<int>(width),static_cast<int>(height));
    }
    overlap_display_={};
    if (decorated_overlap) read_surface(overlap_display_,false,false);
    if (inspect) return;
    std::fill(slots_.begin()+layer_count(),slots_.end(),Layer{});
    scene_base_={};
    story_output_={};
    presented_={};
    last_decorated_endpoint_={};
    presented_gpu_pending_=false;
    gpu_pending_plane_.reset();
    gpu_story_base_=false;
    gpu_scene_unbuilt_=false;
    gpu_wipe_ops_.clear();
    gpu_pending_scene_.reset(); gpu_staged_scene_.reset();
    has_rendered_=!rendered.rgb.empty();
    if (!has_rendered_) dirty_=true;
    else {
        output_=std::move(rendered);
        // A retained scene without a final screen effect already is the
        // pre-message image. Do not execute its one-shot layers a second time.
        if (!dirty_ && !overlapping() && !story_draws_last(slots_,hidden_,screen_slot_))
            story_output_=output_;
    }
    if (message_plane_active_) story_dirty_=true;
    output_changed_=true; ++revision_;
}
const Surface& Layers::surface() {
    output_changed_=false;
    has_rendered_=true;
    if (!overlapping() && has_overlap_decoration()) return overlap_display_;
    if (overlapping()) {
        if (gpu_wipe_pending_) materialize_gpu_pending();
        if (dirty_) {
            draw_wipe(output_,previous_,has_overlap_decoration()?overlap_display_:target_,overlap_type_,overlap_count_,overlap_time_);
            dirty_=false;
        }
        return output_;
    }
    if (!message_plane_active_) {
        if (presented_gpu_pending_) materialize_gpu_pending();
        if (dirty_ || gpu_scene_unbuilt_) {
            compose(output_);
            dirty_=false;
            gpu_scene_unbuilt_=false;
        }
        return output_;
    }
    if (presented_gpu_pending_) materialize_gpu_pending();
    if (dirty_ || story_output_.rgb.empty() || gpu_scene_unbuilt_) {
        compose_story(true);
        dirty_=false;
        story_dirty_=false;
    } else if (story_dirty_) {
        compose_story(false);
        story_dirty_=false;
    } else if (gpu_story_base_) {
        finalize_gpu_story_base();
    }
    return story_output_;
}
const Surface& Layers::scene_surface() {
    has_rendered_=true;
    if (presented_gpu_pending_) materialize_gpu_pending();
    if (!overlapping() && has_overlap_decoration()) return overlap_display_;
    if (dirty_ || gpu_scene_unbuilt_) {
        if (overlapping()) {
            draw_wipe(output_,previous_,has_overlap_decoration()?overlap_display_:target_,overlap_type_,overlap_count_,overlap_time_);
            dirty_=false;
        } else if (message_plane_active_) {
            compose_story(true);
            dirty_=false;
            story_dirty_=false;
        } else {
            compose(output_);
            dirty_=false;
        }
    }
    return output_;
}
void Layers::after_present() {
    presented_=surface();
    gpu_staged_wipe_=gpu_wipe_pending_=false;
    presented_gpu_pending_=false;
    gpu_pending_plane_.reset();
    gpu_story_base_=false;
    gpu_scene_unbuilt_=false;
    gpu_pending_scene_.reset(); gpu_staged_scene_.reset();
    last_decorated_endpoint_={};
}
void Layers::set_presented_solid(Byte r,Byte g,Byte b) {
    if (presented_gpu_pending_) materialize_gpu_pending();
    gpu_staged_wipe_=gpu_wipe_pending_=false;
    presented_.width=width();
    presented_.height=height();
    presented_.rgb.resize(output_.rgb.size());
    for (std::size_t i=0;i<presented_.rgb.size();i+=3) {
        presented_.rgb[i]=r;
        presented_.rgb[i+1]=g;
        presented_.rgb[i+2]=b;
    }
    presented_gpu_pending_=false;
    gpu_pending_plane_.reset();
    gpu_story_base_=false;
    gpu_scene_unbuilt_=false;
    gpu_pending_scene_.reset(); gpu_staged_scene_.reset();
    last_decorated_endpoint_={};
}
} // namespace emberfall::render
