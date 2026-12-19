// Effect passes share the standard scene ping-pong textures. All blending
// below uses the integer conventions of the corresponding PC draw routine.
fn fx_rgba(t: vec4<f32>) -> vec4<i32> {
    return vec4<i32>(round(t * 255.0));
}

fn fx_clip(v: vec3<i32>) -> vec3<i32> {
    return clamp(v, vec3<i32>(0), vec3<i32>(255));
}

fn fx_inside(point: vec2<i32>, rect: vec4<i32>) -> bool {
    let local = point - rect.xy;
    return all(local >= vec2<i32>(0)) && all(local < rect.zw);
}

fn fx_scene(point: vec2<i32>) -> vec3<i32> {
    return fx_rgba(textureLoad(src_texture, point, 0)).rgb;
}

fn fx_sample(point: vec2<i32>) -> vec4<i32> {
    if !fx_inside(point, params.content_rect) { return vec4<i32>(0); }
    return fx_rgba(textureLoad(picture_texture, point - params.content_rect.xy, 0));
}

fn fx_detail(point: vec2<i32>) -> vec4<i32> {
    if !fx_inside(point, params.reserved) { return vec4<i32>(0); }
    return fx_rgba(textureLoad(detail_texture, point - params.reserved.xy, 0));
}

// Two signed 16-bit coordinates in a little-endian RGBA8 table entry.
fn fx_pair(point: vec2<i32>) -> vec2<i32> {
    let word = fx_detail(point);
    let values = word.rb + word.ga * 256;
    return select(values, values - vec2<i32>(65536), values >= vec2<i32>(32768));
}

fn fx_batch_word(idx: i32) -> vec2<i32> {
    return fx_pair(vec2<i32>(idx & 255, idx >> 8u));
}

fn fx_word(point: vec2<i32>) -> i32 {
    let word = fx_pair(point);
    return (word.x & 65535) | (word.y << 16u);
}

fn fx_index(idx: i32) -> i32 {
    return fx_word(vec2<i32>(idx & 255, idx >> 8u));
}

fn fx_over(dst: vec3<i32>, rgb: vec3<i32>, a: i32) -> vec3<i32> {
    if a == 255 { return rgb; }
    return (rgb * a) / 256 + (dst * (256-a)) / 256;
}

fn fx_character(dst: vec3<i32>, rgb: vec3<i32>, a: i32) -> vec3<i32> {
    if a == 0 { return dst; }
    return (rgb * (a+1) + dst * (255-a)) / 256;
}

fn fx_blend_frames(dst: vec3<i32>, a: vec4<i32>, b: vec4<i32>, weights: vec2<i32>, mask: bool) -> vec3<i32> {
    let wa = select(weights.x * 64, weights.x * a.a / 4, mask && a.a != 255);
    let wb = select(weights.y * 64, weights.y * b.a / 4, mask && b.a != 255);
    let rem = select(0, max(0, 16384-wa-wb), mask);
    return fx_clip(a.rgb * wa / 16384 + b.rgb * wb / 16384 + dst * rem / 16384);
}

fn fx_sprite(dst: vec3<i32>, pos: vec2<i32>, kind: i32, weight: i32) -> vec3<i32> {
    let t = fx_sample(pos);
    if kind == 1 {
        if any(pos < vec2<i32>(0)) || any(pos >= params.add_flags.xy) { return dst; }
        return select(t.rgb, dst, all(t.rgb == fx_sample(vec2<i32>(0)).rgb));
    }
    if kind == 42 {
        return fx_clip(dst + vec3<i32>(max(0, t.b - weight)));
    }
    if kind == 71 {
        let signs=vec3<i32>(weight)&vec3<i32>(1,2,4);
        return fx_clip(dst + select(-t.rgb,t.rgb,signs==vec3<i32>(0)));
    }
    if t.a == 0 { return dst; }
    if kind == 131 {
        let gain=fx_clip(t.rgb*abs(weight)/256);
        let value=fx_clip(dst+select(gain,-gain,weight<0));
        return value*t.a/256 + dst*(256-t.a)/256;
    }
    if kind == 2 {
        let a = select(t.a * weight / 256, weight, t.a == 255);
        let b = select(255, 256, t.a == 255) - a;
        return (t.rgb * a + dst * b) / 256;
    }
    return fx_over(dst, t.rgb, t.a);
}

// Each tile stores an ordered index range. The bounds keep even malformed
// command tables from turning a fragment into an unbounded loop.
fn fx_sprites(pixel: vec2<i32>, base: vec3<i32>) -> vec3<i32> {
    let idx = (pixel.y / 32 * params.add_flags.z + pixel.x / 32) * 2;
    let offset = fx_index(idx);
    let count = clamp(fx_index(idx + 1), 0, 256);
    var dst = base;
    for (var i = 0; i < count; i++) {
        let sprite = fx_index(offset + i);
        let rel = pixel - fx_batch_word(sprite);
        if any(rel < vec2<i32>(0)) || any(rel >= fx_batch_word(sprite + 1)) { continue; }
        let pos = fx_batch_word(sprite + 2) + rel;
        let info = fx_batch_word(sprite + 3);
        if info.x == 4 {
            let b = fx_batch_word(sprite + 4) + rel;
            let weights = vec2<i32>(info.y, fx_index(sprite + 5));
            dst = fx_blend_frames(dst, fx_sample(pos), fx_sample(b), weights, params.tex_size.z != 0);
        } else {
            let weight=select(info.y,fx_index(sprite+4),info.x==131);
            dst = fx_sprite(dst, pos, info.x, weight);
        }
    }
    return dst;
}

fn fx_spans(pixel: vec2<i32>, base: vec3<i32>, kind: i32) -> vec3<i32> {
    let offset=fx_index(pixel.y*2);
    let count=clamp(fx_index(pixel.y*2+1),0,256);
    let color=params.color_alpha.rgb;
    let weight=params.color_alpha.w;
    var dst=base;
    for (var i=0; i<count; i++) {
        let bounds=fx_batch_word(offset+i*2);
        if pixel.x<bounds.x || pixel.x>=bounds.y {continue;}
        let data=fx_batch_word(offset+i*2+1);
        switch kind {
            case 51: {
                let packed=data.x+data.y*32768;
                let tint=vec3<i32>(packed>>18u,(packed>>9u)&511,packed&511)-vec3<i32>(255);
                dst=fx_clip(dst+tint);
            }
            case 81: {
                let sample=fx_sample(vec2<i32>(pixel.x-data.x,data.y));
                dst=(sample.rgb*weight + dst*(256-weight))/256;
            }
            case 83: {
                let keep=(100-data.x)*128/100;
                dst=dst*keep/128+color*data.x/100;
            }
            case 135: {
                dst=(dst*(255-weight)+color*weight)/256;
            }
            default: {
                let alpha=255-(pixel.x-bounds.x+data.x)*4;
                dst=select((color*alpha+dst*(255-alpha))/256,color,data.x<0);
            }
        }
    }
    return dst;
}

// Exact half-integer comparisons for the ripple's rounded normal. The
// approximation is never used to decide which texel owns a boundary.
fn fx_product(a: u32, b: u32) -> vec2<u32> {
    let lo=(a & 65535u)*(b & 65535u);
    let mid=(a>>16u)*(b&65535u)+(b>>16u)*(a&65535u)+(lo>>16u);
    return vec2<u32>((a>>16u)*(b>>16u)+(mid>>16u), (mid<<16u)|(lo&65535u));
}

fn fx_normal_at_least(square: vec2<u32>, d2: u32, q: i32) -> bool {
    let threshold=u32(max(0,q*2-1));
    let bound=fx_product(threshold*threshold,d2);
    return square.x>bound.x || (square.x==bound.x && square.y>=bound.y);
}

fn fx_normal(n: i32, d2: i32, distance: f32) -> i32 {
    let v=u32(abs(n))*512u;
    let square=fx_product(v,v);
    var q=i32(f32(v)*0.5/distance+0.5);
    if !fx_normal_at_least(square,u32(d2),q) {q--;}
    else if fx_normal_at_least(square,u32(d2),q+1) {q++;}
    return select(q,min(0,1-q),n<0);
}

fn fx_ripple(pixel: vec2<i32>) -> vec2<i32> {
    let delta=pixel-params.color_alpha.xy;
    let d2=max(1,delta.x*delta.x+delta.y*delta.y);
    let distance=sqrt(f32(d2));
    var bucket=i32(distance+0.5);
    if d2<=bucket*(bucket-1) {bucket--;}
    else if d2>bucket*(bucket+1) {bucket++;}
    let last=min(params.color_alpha.z,i32(arrayLength(&wipe_data))-1);
    if last<0 {return pixel;}
    let power=wipe_data[clamp(bucket,0,last)];
    if power==0 {return pixel;}
    // Lanes 2 and 3 share the horizontal numerator from lane 1.
    let x=delta.x-max(0,(pixel.x&3)-1);
    let normal=vec2<i32>(fx_normal(x,d2,distance),fx_normal(delta.y,d2,distance));
    return pixel+((normal*power)>>vec2<u32>(16));
}

fn fx_stretch(rel: vec2<i32>) -> vec3<i32> {
    let block = clamp(params.color_alpha.x, 0, 5);
    if block == 0 {
        let x = rel.x * params.op_meta.y / max(1, params.dst_rect.z);
        return fx_sample(vec2<i32>(x, rel.y * params.color_alpha.y / 256)).rgb;
    }
    let cell = rel * block;
    if block == 2 {
        // The original MMX path doubles the lower left sample.
        return (fx_sample(cell).rgb + fx_sample(cell + vec2<i32>(1,0)).rgb +
                fx_sample(cell + vec2<i32>(0,1)).rgb * 2) / 4;
    }
    var sum = vec3<i32>(0);
    for (var y = 0; y < block; y++) {
        for (var x = 0; x < block; x++) {
            sum += fx_sample(cell + vec2<i32>(x,y)).rgb;
        }
    }
    return sum / (block * block);
}

fn fx_turn_sample(rel: vec2<i32>) -> vec4<i32> {
    let filter_mode=params.color_alpha.y;
    if filter_mode<0 {
        let x=fx_pair(vec2<i32>(rel.x,0)).x;
        let y=fx_pair(vec2<i32>(rel.y,0)).y;
        return fx_sample(vec2<i32>(x,y));
    }
    // 13 bits per UV, two signed neighbor selectors, one validity bit.
    let uv=fx_word(rel);
    if uv==0 {return vec4<i32>(0);}
    let xy=vec2<i32>(uv&8191,(uv>>13u)&8191);
    let a=fx_sample(xy);
    if filter_mode==0 {return a;}
    let weights=fx_detail(rel+vec2<i32>(0,params.dst_rect.w));
    // A first weight of 256 folds to zero and all others must then be zero.
    if weights.x==0 {return a;}
    let selector=vec2<i32>((uv>>26u)&3,(uv>>28u)&3);
    let step=params.src_rect.xy+(selector & vec2<i32>(1));
    let candidate=xy+select(step,-step,selector>=vec2<i32>(2));
    let other=select(xy,candidate,(candidate>=vec2<i32>(0))&(candidate<params.src_rect.zw));
    let b=fx_sample(vec2<i32>(other.x,xy.y));
    let c=fx_sample(vec2<i32>(xy.x,other.y));
    return (a*weights.x+b*weights.y+c*weights.z+fx_sample(other)*weights.w)/256;
}

fn fx_render(pixel: vec2<i32>, base: vec3<i32>) -> vec3<i32> {
    let id = params.add_flags.w;
    let size = params.op_meta.yz;
    let w = size.x;
    let h = size.y;
    let src = params.src_rect;
    let dst = params.dst_rect;
    let rgb = params.color_alpha.rgb;
    let amount = params.color_alpha.w;
    let add = params.add_flags.rgb;
    let rel = pixel - dst.xy;
    let pos = src.xy + rel;
    switch id {
        case 1, 2, 42, 71, 131: {
            if !fx_inside(pixel, dst) { return base; }
            if id==131 && any(rel>=src.zw) {return base;}
            return fx_sprite(base, pos, id, amount);
        }
        case 3: {
            if !fx_inside(pixel, dst) { return base; }
            let delta = pixel - max(dst.xy, vec2<i32>(0));
            let t = fx_sample((src.xy + src.zw * delta) / 65536);
            let mask = params.tex_size.z != 0;
            if select(all(t == fx_sample(vec2<i32>(0))), t.a == 0, mask) { return base; }
            let a = select(amount, t.a * amount / 256, mask);
            if a >= 255 { return t.rgb; }
            return t.rgb * a / 256 + base * (255-a) / 256;
        }
        case 4: {
            if !fx_inside(pixel, dst) { return base; }
            return fx_blend_frames(base, fx_sample(pos), fx_detail(src.zw + rel), rgb.xy, rgb.z != 0);
        }
        case 5, 6: {
            if !fx_inside(pixel, dst) { return base; }
            if id == 6 { return fx_clip(base + rgb); }
            return (rgb * amount + base * (256-amount)) / 256;
        }
        case 7, 8: {
            let outer = fx_pair(vec2<i32>(0, pixel.y));
            let hole = fx_pair(vec2<i32>(1, pixel.y));
            if pixel.x < outer.x || pixel.x >= outer.y ||
               (pixel.x >= hole.x && pixel.x < hole.y) { return base; }
            if id == 8 { return fx_clip(base + rgb); }
            return (base * amount + rgb) / 256;
        }
        case 9: { return fx_sprites(pixel, base); }
        case 13: {
            let bits=fx_detail(vec2<i32>(pixel.x/32,pixel.y))[(pixel.x/8)&3];
            return select(base, rgb, (bits & (1 << u32(pixel.x & 7)))!=0);
        }
        case 15: {
            if pixel.y>=h/2 {return base;}
            let direction=1-2*rgb.y;
            var gain=0;
            for (var i=0;i<5;i++) {
                if (rgb.z&(1<<u32(i)))==0 {continue;}
                let start=(w*rgb.y+direction*(i-2)*96)*256;
                let left=(start+direction*(i*128+96)*pixel.y)>>8u;
                let x=pixel.x-left;
                if x<0 || x>=48 {continue;}
                let shade=rgb.x+(7-i)*(h/2)*256/7-(336+pixel.y)*256;
                gain+=max(0,(shade+min(x,48-x)*2048)/256);
            }
            return fx_clip(base+vec3<i32>(gain));
        }
        case 22, 23, 24, 26, 28: {
            let row = fx_pair(vec2<i32>(0, pixel.y));
            if id == 28 { return select(rgb, base, pixel.x >= row.x && pixel.x < row.y); }
            if id == 26 {
                var extra = 0;
                if row.x >= 0 && pixel.x / 2 <= row.x / 2 {
                    extra = (row.x / 2 - pixel.x / 2) * 4;
                }
                if row.y >= 0 && row.y < w && pixel.x / 2 >= row.y / 2 && pixel.x / 2 < w / 2 {
                    extra += (pixel.x / 2 - row.y / 2) * 4;
                }
                return fx_clip(base + vec3<i32>(extra));
            }
            if id == 24 {
                if pixel.y < dst.y {return base;}
                return fx_scene(vec2<i32>(pixel.x,row.x));
            }
            if id == 23 {
                let x = pixel.x - row.x;
                if x < 0 || x >= w { return vec3<i32>(0); }
                return fx_scene(vec2<i32>(x,pixel.y));
            }
            let x = pixel.x + row.x;
            if row.y == 0 || x < 0 || x >= w { return base; }
            return base * 160 / 256 + fx_scene(vec2<i32>(x,pixel.y)) * 96 / 256;
        }
        case 29: {
            if !fx_inside(pixel, dst) {return base;}
            let data = fx_detail(rel / vec2<i32>(8,2));
            let gray = data[(rel.x / 2) & 3];
            return vec3<i32>(gray * amount / 256) + base * (256-amount) / 256;
        }
        case 31: { return vec3<i32>(128) + (base - vec3<i32>(128)) * amount / 256; }
        case 32: { return fx_scene(vec2<i32>(pixel.x, min(pixel.y,amount))); }
        case 33: {
            // MMX processes pairs, then copies the penultimate pixel to the edge.
            let x = select(pixel.x, w-2, w >= 2 && pixel.x == w-1);
            let index = pixel.y * w + x;
            let a = fx_scene(vec2<i32>(x, pixel.y));
            if index >= 2 * (w*h/2 - 1) { return a; }
            let b = fx_scene(vec2<i32>((index+1)%w,(index+1)/w));
            let embossed = vec3<i32>(128) + ((a-b) >> vec3<u32>(1));
            return embossed * amount / 256 + a * (256-amount) / 256;
        }
        case 36: {
            if !fx_inside(pixel, dst) {return base;}
            return fx_stretch(rel);
        }
        case 37: { return fx_sample(src.xy + pixel * src.zw / 65536).rgb; }
        case 40: {
            if !fx_inside(pixel, dst) || any(pos < vec2<i32>(0)) || any(pos >= add.xy) ||
               (!fx_inside(pos, params.content_rect) && !fx_inside(pos, params.reserved)) { return base; }
            let a=fx_sample(pos);
            let b=fx_detail(pos);
            if rgb.z == 0 { return fx_clip(a.rgb * rgb.x / 256 + b.rgb * rgb.y / 256); }
            let aa = rgb.x * a.a / 256;
            let ab = rgb.y * b.a / 256;
            let total=aa+ab;
            let shade=fx_clip((a.rgb*aa+b.rgb*ab)/256);
            return fx_clip((shade*total + base*(256-total))/256);
        }
        case 41: { return fx_sample(pixel + src.xy).rgb; }
        case 43: {
            if !fx_inside(pixel,dst) {return base;}
            let block = max(src.xy,vec2<i32>(1));
            let at = rel / block;
            let slot = (at.x + at.y * (dst.z / block.x)) % 101;
            let s = fx_detail(vec2<i32>(slot,0));
            return fx_scene(dst.xy + at * block + s.xy % block);
        }
        case 48: {
            let row=fx_pair(vec2<i32>(0,pixel.y));
            if rel.y<0 || rel.y>=dst.w || pixel.x<row.x || pixel.x>=row.x+dst.z {return base;}
            let q=vec2<i32>(pixel.x-row.x,row.y);
            if params.op_meta.w!=0 {
                if params.tex_size.z==0 || amount<=0 {return base;}
                return fx_sprite(base,q,2,amount);
            }
            return fx_sprite(base,q,select(0,1,params.tex_size.z==0),0);
        }
        case 50: {
            if !fx_inside(pixel, dst) {return base;}
            return fx_clip(base + rgb + (add-rgb) * rel.y / max(1,dst.w));
        }
        case 51, 81, 83, 85, 135: {return fx_spans(pixel,base,id);}
        case 56: {
            if any(pixel < dst.xy) {return base;}
            let cell = max(dst.zw,vec2<i32>(1));
            let wrapped = rel % cell;
            if params.tex_size.z == 0 {return fx_sprite(base,wrapped,1,0);}
            return fx_sprite(base,wrapped,0,0);
        }
        case 60, 101: {
            let m=fx_detail(pixel+src.zw).rgb;
            if id==60 {
                let weight=fx_clip(m*rgb.x + vec3<i32>(rgb.y));
                return (base*(vec3<i32>(256)-weight)+fx_sample(pixel+src.xy).rgb*weight)/256;
            }
            let shift = ((m.bg - vec2<i32>(128))*rgb.x) >> vec2<u32>(8);
            let here = clamp(pixel+shift,vec2<i32>(0),size-vec2<i32>(1));
            return fx_scene(here)*(128-rgb.y)/128 + fx_sample(here+src.xy).rgb*rgb.y/128;
        }
        case 64: {
            let here = (dst.xy + vec2<i32>(src.x,src.z)*pixel.x + vec2<i32>(src.y,src.w)*pixel.y) >> vec2<u32>(16);
            if any(here < vec2<i32>(0)) || any(here >= dst.zw) {return base;}
            let t = fx_sample(here);
            if amount==1 && all(t.rgb==rgb) {return base;}
            let alpha = select(t.a * (256*params.op_meta.w/100) / 256, 255, amount==0 || amount==1);
            return fx_over(base,fx_clip(t.rgb+add),alpha);
        }
        case 67: {
            let row=fx_pair(vec2<i32>(2,pixel.y));
            if row.y==0 {return base;}
            let x=(fx_word(vec2<i32>(0,pixel.y))+fx_word(vec2<i32>(1,pixel.y))*pixel.x)>>16u;
            if x<0 || x>=dst.z {return base;}
            let t=fx_sample(vec2<i32>(x,row.x));
            return select(t.rgb,(t.rgb*t.a+base*(255-t.a))/256,amount!=0);
        }
        case 69: {
            let here=fx_ripple(pixel);
            return (fx_sample(here-src.xy).rgb*add.x+fx_detail(here-src.zw).rgb*add.y)/256;
        }
        case 72: {
            let here=pixel+vec2<i32>(amount,0);
            if pixel.x >= min(w,dst.x+params.content_rect.x+params.content_rect.z)-amount ||
               fx_sample(rel).a==0 {return base;}
            return fx_scene(here);
        }
        case 74: {
            let mirrored=pixel>=vec2<i32>(rgb.z,amount);
            let delta=select(pixel,size-vec2<i32>(1)-pixel,mirrored);
            let start=select(src.xy,src.zw,mirrored);
            let stride=select(dst.xy,dst.zw,mirrored);
            let here=(start+delta*stride)>>vec2<u32>(16);
            return (fx_scene(here)*rgb.x+base*rgb.y)/256;
        }
        case 76: {
            let vertical=rgb.z!=0;
            if vertical && pixel.x>=w/2*2 {return base;}
            let axis=select(w,h,vertical);
            let lane=select(pixel.y,pixel.x,vertical);
            let offset=select(pixel.x,pixel.y,vertical);
            let start=src.z+(src.w-src.z)*max(0,offset-1)/axis;
            var sum=vec3<i32>(0);
            for (var i=0; i<min(rgb.x,255); i++) {
                sum+=fx_sample(src.xy+select(vec2<i32>(start+i,lane),vec2<i32>(lane,start+i),vertical)).rgb;
            }
            return (sum/2*rgb.y/65536)*2;
        }
        case 78, 121: {
            let a=fx_sample(pixel-src.xy);
            let b=fx_detail(rel);
            if a.a==0 || b.a==0 {return base;}
            if id==78 {
                let alpha=select(a.a,256,a.a==255)*select(b.a,256,b.a==255)/256;
                return fx_clip(base + rgb*alpha/256);
            }
            let alpha = (b.a+1)*a.a/256*params.op_meta.w/256;
            let shade = a.rgb*amount/256 + rgb;
            return (shade*alpha + base*(256-alpha))/256;
        }
        case 80: {
            let row=fx_pair(vec2<i32>(0,pixel.y));
            let q=vec2<i32>(rel.x,row.x);
            if row.y==0 || !fx_inside(q,params.content_rect) {return base;}
            let t=fx_sample(q);
            if select(all(t.rgb==fx_sample(vec2<i32>(0)).rgb),t.a==0,amount==2) {return base;}
            let a=select(row.y,t.a*row.y/256,amount==2);
            return t.rgb*a/256+base*(256-a)/256;
        }
        case 82: {
            if pixel.x>=amount || pixel.y>=rgb.y {return base;}
            let phase=fx_word(vec2<i32>(0,pixel.y));
            let step=fx_word(vec2<i32>(1,pixel.y));
            let row=fx_pair(vec2<i32>(2,pixel.y));
            let tint=vec3<i32>(row.y,fx_pair(vec2<i32>(3,pixel.y)));
            let fraction=(phase&65535)+(step&65535)*pixel.x;
            let x=((phase>>16u)+(step>>16u)*pixel.x+(fraction>>16u))%max(1,rgb.x);
            let t=fx_sample(vec2<i32>(x,row.x));
            let shade=fx_clip(t.rgb+tint);
            if rgb.z==0 || t.a==255 {return shade;}
            return (shade*t.a+base*(256-t.a))/256;
        }
        case 86: {
            let row=fx_pair(vec2<i32>(0,pixel.y));
            if row.y<=0 || select(rel.x>=row.x,rel.x<row.x,params.op_meta.w!=0) {return base;}
            let t=fx_sample(vec2<i32>(rel.x,row.y-1));
            return fx_over(base,t.rgb,t.a*amount/256);
        }
        case 91: {
            let row=fx_pair(vec2<i32>(0,pixel.y));
            if row.y==0 {return base;}
            return fx_sprite(base,vec2<i32>(rel.x,row.x),2,row.y-1);
        }
        case 92, 93: {
            let row=fx_pair(vec2<i32>(0,pixel.y));
            if rel.y<0 || rel.y>=dst.w || pixel.x<row.x || pixel.x>=row.x+dst.z {return base;}
            let q=vec2<i32>(pixel.x-row.x+add.z,row.y);
            let t=fx_sample(q);
            if id==93 {return select(base,t.rgb,fx_inside(q,params.content_rect));}
            if params.tex_size.z==0 {return fx_sprite(base,q,1,0);}
            if t.a==0 {return base;}
            return select(t.rgb*t.a/256+base*(255-t.a)/256,t.rgb,t.a==255);
        }
        case 96: {
            let t=fx_sample(rel);
            let shade=fx_detail(vec2<i32>(0,pixel.y)).rgb + t.rgb * (256-amount)/256;
            return fx_over(base,shade,t.a);
        }
        case 97: {
            if !fx_inside(pixel,dst) || !fx_inside(pixel,params.content_rect) {return base;}
            let r=pixel-params.content_rect.xy;
            let alpha=fx_detail(vec2<i32>(r.x/4,r.y))[r.x&3];
            return fx_over(base,fx_sample(pixel).rgb,alpha);
        }
        case 100: {
            if any(rel<vec2<i32>(0)) || any(rel>=size) {return select(base,fx_clip(rgb),amount!=0);}
            return fx_scene(rel);
        }
        case 102: {
            let cell=max(dst.zw,vec2<i32>(1));
            let q=select((rel%cell)*src.xy,src.zw+pixel*src.xy,pixel<dst.xy+dst.zw)>>vec2<u32>(16);
            let t=fx_sample(q);
            let mask=params.tex_size.z!=0;
            if select(all(t.rgb==rgb),t.a==0,mask) {return base;}
            let alpha=amount*256/100;
            let a=select(alpha,t.a*alpha/256,mask);
            if amount==100 && (!mask || a==255) {return t.rgb;}
            return t.rgb*a/256+base*(255-a)/256;
        }
        case 105: {
            let q=fx_pair(pixel);
            if q.y==0 {return base;}
            let t=fx_sample(vec2<i32>(q.x,q.y-1));
            let alpha=t.a*amount/100;
            return select((t.rgb*alpha+base*(256-alpha))/256,t.rgb,alpha==255);
        }
        case 107: {
            if pixel.y < dst.y || pixel.y >= dst.w {return base;}
            let row=fx_pair(vec2<i32>(0,pixel.y));
            let t=fx_sample(vec2<i32>(pixel.x-row.x,row.y));
            let a=t.a*amount/256;
            return select((t.rgb*a+base*(256-a))/256,t.rgb,a==255);
        }
        case 110: {
            let t = fx_sample(rel);
            let y = pixel.y+max(0,-dst.y);
            let opacity=clamp(rgb.x+(rgb.y-rgb.x)*y/max(1,dst.w),0,256);
            return fx_over(base,t.rgb,t.a*opacity/256);
        }
        case 112: {
            let t=fx_sample(rel);
            let mode=src.x;
            let span=src.y;
            let grad=src.z;
            var k=select(rel.y,rel.x,mode==1)+span-src.w;
            if mode!=0 && mode!=1 {
                let y=pixel.y-max(0,dst.y);
                k=pixel.x+select(y,h-y,mode==2)-(src.w-span+dst.x+dst.y);
            }
            var boost=vec3<i32>(0);
            if k>=0 && k<span {
                boost=rgb;
                if grad>0 && k<grad {boost=rgb*k/grad;}
                else if grad>0 && k>=span-grad {boost=rgb*(span-k)/grad;}
            }
            return fx_over(base,fx_clip(t.rgb+fx_clip(boost)),t.a);
        }
        case 122, 136: {
            let row=fx_pair(vec2<i32>(0,pixel.y));
            if pixel.x<row.x || pixel.x>=row.y {return base;}
            if id==122 {return fx_sample(src.xy + pixel * src.zw / 65536).rgb;}
            let t=fx_sample(rel);
            if t.a==0 {return base;}
            let a=(t.a+1)*amount/256;
            let shade=fx_clip(t.rgb*add.x/256+rgb);
            return (shade*a+base*(256-a))/256;
        }
        case 123: {
            let t = fx_sample(rel);
            let m = fx_detail(pixel).rgb;
            let v = select(m, vec3<i32>(255)-m, rgb.z!=0);
            let weight=fx_clip(v*rgb.x+vec3<i32>(rgb.y))*t.a/256;
            return (t.rgb*weight+base*(vec3<i32>(256)-weight))/256;
        }
        case 128, 129: {
            let y=(base.r*76 + base.g*150 + base.b*29)/256;
            let tone=select(vec3<i32>(y),rgb*y/256,id==128);
            return (base*(256-amount)+tone*amount)/256;
        }
        case 139: {
            let t=fx_sample(rel);
            if !fx_inside(pixel,src) {return fx_over(base,t.rgb,t.a);}
            let q=fx_pair((pixel-src.xy)/max(vec2<i32>(1),rgb.xy));
            let picked=fx_sample(q);
            if picked.a==0 {return base;}
            if rgb.z==0 {
                if t.a==0 {return base;}
                return select((picked.rgb*t.a+base*(255-t.a))/256,picked.rgb,t.a==255);
            }
            let a=select(amount,picked.a*100/255,amount<0)*256/100;
            return (picked.rgb*a+base*(256-a))/256;
        }
        case 140: {
            if !fx_inside(pixel,dst) {return base;}
            let t=fx_turn_sample(rel);
            if t.a==0 {return base;}
            let alpha=256*t.a*amount/(100*255);
            let shade=fx_clip(t.rgb+add);
            if rgb.x==0 {return (shade*alpha+base*(256-alpha))/256;}
            if rgb.x==1 {return fx_clip(base+shade*alpha/256);}
            if rgb.x==2 {return fx_clip(base-shade*alpha/256);}
            return shade;
        }
        default: {
            // Character-only filters share the same unscaled crop.
            if !fx_inside(pixel,dst) || any(rel>=src.zw) || !fx_inside(pos,params.content_rect) {return base;}
            let t=fx_sample(pos);
            if id==90 {return select(rgb,base,t.a==amount);}
            if t.a==0 {return base;}
            if id==120 {
                let light=(77*t.r+150*t.g+29*t.b)/256;
                let shift=vec3<i32>(fx_pair(vec2<i32>(0,light)),fx_pair(vec2<i32>(1,light)).x);
                return (fx_clip(t.rgb+shift)*t.a+base*(256-t.a))/256;
            }
            if id==130 {
                let shade=(((t.rgb*rgb & vec3<i32>(65535))/256)+add) & vec3<i32>(255);
                return fx_character(base,shade,t.a);
            }
            let y=(t.b*29+t.g*150)/256 + t.r*76/256;
            let shade=select(vec3<i32>(y),rgb*y/256,id==127);
            return fx_character(base,(shade*amount+t.rgb*(256-amount))/256,t.a);
        }
    }
}

@fragment
fn fs_effect(input: VertexOutput) -> @location(0) vec4<f32> {
    let pixel = vec2<i32>(input.position.xy);
    return pack_rgb(vec3<u32>(fx_clip(fx_render(pixel,fx_scene(pixel)))));
}
