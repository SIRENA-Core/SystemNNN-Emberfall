// CAllSimpleWipe uses an outgoing scene (src_texture) and a separately
// captured incoming scene (picture_texture). Reversing swaps both the clock
// and the two sources. Only scanline boundaries depend on CPU floating point.
@group(0) @binding(3) var<storage, read> wipe_data: array<i32>;

fn wipe_sample(incoming: bool, p: vec2<i32>) -> vec3<u32> {
    var pixel: vec4<f32>;
    if incoming {
        pixel = textureLoad(picture_texture, p, 0);
    } else {
        pixel = textureLoad(src_texture, p, 0);
    }
    return vec3<u32>(to_u8(pixel.r), to_u8(pixel.g), to_u8(pixel.b));
}

fn wipe_edge(p: vec2<i32>, x: i32, gradient: i32, reversed: bool) -> vec3<u32> {
    let distance = p.x - x;
    if distance < 0 { return wipe_sample(!reversed, p); }
    if distance >= gradient { return wipe_sample(reversed, p); }
    // The two terms are truncated independently, unlike the default fade.
    let old_weight = u32(distance * (256 / max(1, gradient)));
    return ((wipe_sample(reversed, p) * old_weight) >> vec3<u32>(8u))
         + ((wipe_sample(!reversed, p) * (256u - old_weight)) >> vec3<u32>(8u));
}

fn wipe_shards(p: vec2<i32>, reversed: bool) -> vec3<u32> {
    // [previous, left, end, shift_x, source_y] records in reverse draw order.
    var link = wipe_data[p.y];
    for (var face = 0; face < 32 && link != 0; face++) {
        if p.x >= wipe_data[link + 1] && p.x < wipe_data[link + 2] {
            let source = vec2<i32>(p.x - wipe_data[link + 3], wipe_data[link + 4]);
            return wipe_sample(reversed, source);
        }
        link = wipe_data[link];
    }
    return wipe_sample(!reversed, p);
}

fn wipe_blinds(p: vec2<i32>, h: i32, kind: i32, t: i32, n: i32, reversed: bool) -> vec3<u32> {
    let split = kind >= 46;
    let down = kind < 44 || (split && p.y >= h / 2);
    let first = select(0, h / 2, split && down);
    let end = select(h, h / 2, split && !down);
    let travel = ((h + h / 8 + 28) / select(1, 2, split)) * t / n;
    let row = select(first + travel, end - travel, down);
    let sign_y = select(-1, 1, down);
    let distance = (p.y - row) * sign_y;
    if distance < 0 { return wipe_sample(reversed, p); }
    // Invert the accelerating sequence 0,1,3,6,...,28,36,44,... without
    // iterating over the height of the canvas in every fragment.
    var source_index = -1;
    for (var k = 0; k < 8; k++) {
        if distance == k * (k + 1) / 2 { source_index = k; }
    }
    if distance >= 36 && (distance - 36) % 8 == 0 {
        source_index = 8 + (distance - 36) / 8;
    }
    let y = row + source_index * sign_y;
    if source_index >= 0 && y >= first && y < end {
        return wipe_sample(reversed, vec2<i32>(p.x, y));
    }
    return wipe_sample(!reversed, p);
}

fn wipe_slots(p: vec2<i32>, size: vec2<i32>, kind: i32) -> vec3<u32> {
    let horizontal = kind >= 74;
    let bands = kind - select(67, 72, horizontal);
    let along = select(p.y, p.x, horizontal);
    let across = select(p.x, p.y, horizontal);
    let length_px = select(size.y, size.x, horizontal);
    let stride = select(size.x, size.y, horizontal) / bands;
    // The last band owns the remainder, including the entire width when
    // the band count exceeds the number of pixels.
    let band = select(bands - 1, min(bands - 1, across / max(1, stride)), stride > 0);
    let phase = (along - wipe_data[band] + 2 * length_px) % (2 * length_px);
    let coord = phase % length_px;
    return wipe_sample(phase >= length_px, select(vec2<i32>(p.x, coord), vec2<i32>(coord, p.y), horizontal));
}

fn wipe_mosaic(p: vec2<i32>, size: vec2<i32>, t: i32, midpoint: i32, reversed: bool) -> vec3<u32> {
    let block = clamp((t + 1) * 64 / midpoint, 1, 64);
    let tail = size % vec2<i32>(block);
    let limit = select(tail, vec2<i32>(block), tail == vec2<i32>(0));
    let first = u32(t + 1) * 214013u + 2531011u;
    let second = first * 214013u + 2531011u;
    let jitter = vec2<i32>((vec2<u32>(first, second) >> vec2<u32>(16u)) & vec2<u32>(32767u)) % limit;
    return wipe_sample(reversed, (p / vec2<i32>(block)) * block + jitter);
}

fn wipe_pixel(p: vec2<i32>) -> vec3<u32> {
    let kind = params.color_alpha.x;
    let frame = params.color_alpha.y;
    let n = params.color_alpha.z;
    let size = params.op_meta.yz;
    if frame == 0 || frame >= n { return wipe_sample(frame >= n, p); }
    let midpoint = max(1, n / 2);
    let reversed = kind == 7 || (kind >= 14 && kind <= 17) || kind == 20 || kind == 21 ||
        kind == 25 || (kind >= 28 && kind <= 37 && kind % 2 == 1) ||
        ((kind == 38 || kind == 40 || (kind >= 80 && kind <= 83)) && frame >= midpoint) ||
        (kind >= 42 && kind <= 47 && kind % 2 == 1) || (kind >= 51 && kind <= 53) ||
        (kind >= 57 && kind <= 59) || (kind == 60 && frame > midpoint) ||
        kind == 67 || kind == 68 || kind == 79 || kind == 85 || kind == 87 ||
        kind == 89 || kind == 92 || kind == 93 || kind == 95;
    let t = select(frame, n - frame, reversed);
    let middle = size / vec2<i32>(2);
    let w = size.x;
    let h = size.y;

    if kind == 0 {
        let a = u32(256 * t / n);
        return (wipe_sample(false, p) * (256u - a) + wipe_sample(true, p) * a + vec3<u32>(128u)) >> vec3<u32>(8u);
    }
    if kind <= 2 {
        let blocks = (select(w, h, kind == 2) + 31) / 32;
        let position = (blocks + 16) * t / n;
        let complete = clamp(position - 15, 0, blocks);
        let coord = select(p.x, p.y, kind == 2);
        let block = coord / 32;
        let exposed = select(0, min(position + 1, 15) - (block - complete), block < position);
        return wipe_sample(block < complete || coord % 16 < exposed, p);
    }
    if kind == 3 {
        let row = middle.y - p.y / 2;
        let exposed = middle.y * t / n;
        return wipe_sample(select((row < exposed), (row >= middle.y - exposed), p.y % 2 == 1), p);
    }
    if kind <= 5 {
        let edge = clamp((w + h) * (n - t) / n - p.y, 0, w);
        if p.x >= edge { return wipe_sample(true, vec2<i32>(p.x - edge, p.y)); }
        return wipe_sample(false, vec2<i32>(p.x + select(0, w - edge, kind == 5), p.y));
    }
    if kind <= 8 {
        let left = wipe_data[2 * p.y];
        let right = wipe_data[2 * p.y + 1];
        if kind != 8 { return wipe_sample((p.x >= left && p.x < right) != reversed, p); }
        if p.x < left { return wipe_sample(false, p); }
        if p.x < right { return wipe_sample(true, vec2<i32>(p.x - left, p.y)); }
        return wipe_sample(false, vec2<i32>(p.x - right + left, p.y));
    }
    if kind == 9 {
        let dx = wipe_data[p.y];
        if t <= n / 4 {
            return wipe_sample(p.y <= middle.y && p.x >= middle.x && p.x < middle.x + dx, p);
        }
        if t <= 3 * n / 4 {
            let shift = select(0, select(-dx, dx, t <= n / 2), p.y > middle.y);
            return wipe_sample(p.x >= middle.x + shift, p);
        }
        return wipe_sample(p.y > middle.y || p.x < middle.x - dx || p.x >= middle.x, p);
    }
    if kind <= 17 || (kind >= 61 && kind <= 64) {
        let push = kind >= 61;
        let direction = select((kind - 10) % 4, kind - 61, push);
        let axis = vec2<i32>(select(0, 1, direction == 3) - select(0, 1, direction == 1),
                             select(0, 1, direction == 0) - select(0, 1, direction == 2));
        let displacement = size * select(n - t, t, push) / vec2<i32>(n);
        let source = p + axis * displacement * select(1, -1, push);
        if all(source >= vec2<i32>(0)) && all(source < size) {
            return wipe_sample(push == reversed, source);
        }
        if push { return wipe_sample(true, source + axis * size); }
        return wipe_sample(reversed, p);
    }
    if kind <= 21 {
        let vertical = kind % 2 == 0;
        let center_px = select(middle.x, middle.y, vertical);
        let delta = center_px * (n - t) / n;
        let coord = select(p.x, p.y, vertical);
        if coord >= center_px - delta && coord < center_px + delta { return wipe_sample(reversed, p); }
        let shift = select(-delta, delta, coord < center_px);
        return wipe_sample(!reversed, p + select(vec2<i32>(shift, 0), vec2<i32>(0, shift), vertical));
    }
    if kind == 22 {
        let edge = 2 * w * t / n;
        let x = select(max(p.x, edge - 1), min(p.x, edge - w), edge >= w);
        return wipe_sample(edge >= w, vec2<i32>(x, p.y));
    }
    if kind == 23 || kind == 73 {
        let dy = wipe_data[0];
        let split = h - dy;
        if p.y >= split {
            return wipe_sample(false, vec2<i32>(p.x, select(p.y, p.y - split, kind == 73)));
        }
        return wipe_sample(true, vec2<i32>(p.x, select(p.y + dy, p.y, kind == 73)));
    }
    if kind == 24 || kind == 25 || kind == 36 || kind == 37 || (kind >= 48 && kind <= 59) {
        var gradient = 0;
        if kind >= 48 { gradient = 64 << u32((kind - 48) % 3); }
        return wipe_edge(p, wipe_data[p.y], gradient, reversed);
    }
    if kind == 26 || kind == 27 {
        let x = p.x + wipe_data[p.y];
        if kind == 27 && (x < 0 || x >= w) { return vec3<u32>(0u); }
        return wipe_sample(frame >= n / 2, vec2<i32>(clamp(x, 0, w - 1), p.y));
    }
    if (kind >= 28 && kind <= 33) || kind == 78 || kind == 79 {
        let i = p.y * 4;
        let inside = (p.x >= wipe_data[i] && p.x < wipe_data[i + 1]) ||
                     (p.x >= wipe_data[i + 2] && p.x < wipe_data[i + 3]);
        return wipe_sample(inside != reversed, p);
    }
    if kind == 34 || kind == 35 { return wipe_shards(p, reversed); }
    if kind == 38 { return wipe_mosaic(p, size, t, midpoint, reversed); }
    if kind == 39 { return wipe_sample(wipe_data[p.y] != 0, p); }
    if kind == 40 || kind == 60 {
        let a = wipe_sample(reversed, p);
        let b = wipe_sample(!reversed, p);
        if kind == 40 {
            let gain = u32(min(256, 256 * t / select(midpoint, n - midpoint, reversed)));
            return min(vec3<u32>(255u), a + ((b * gain) >> vec3<u32>(8u)));
        }
        let alpha = u32(256 * t / midpoint);
        return (a * (256u - alpha) + ((a * b) >> vec3<u32>(8u)) * alpha) >> vec3<u32>(8u);
    }
    if kind == 41 {
        let fold = h * t / n;
        let reflected = min(max(0, fold - 1), h - fold);
        if p.y < fold { return wipe_sample(true, p); }
        if p.y < fold + reflected { return wipe_sample(true, vec2<i32>(p.x, 2 * fold - 2 - p.y)); }
        return wipe_sample(false, p);
    }
    if kind <= 47 { return wipe_blinds(p, h, kind, t, n, reversed); }
    if kind <= 68 {
        let edge = (w + h + 64) * t / n - 64;
        let distance = select(p.y, h - p.y, kind == 66 || kind == 67);
        return wipe_edge(p, edge - distance, 64, reversed);
    }
    if kind <= 77 {
        if frame == n - 1 { return wipe_sample(true, p); }
        return wipe_slots(p, size, kind);
    }
    if kind <= 83 {
        let radius = size / vec2<i32>(8 << u32(kind - 80));
        let progress = min(t, midpoint);
        let begin = ((middle - radius) * progress) / vec2<i32>(midpoint);
        let end = size + ((middle + radius - size) * progress) / vec2<i32>(midpoint);
        let scale = max(vec2<i32>(1), end - begin) * 65536 / size;
        return wipe_sample(reversed, begin + ((p * scale) >> vec2<u32>(16u)));
    }
    if kind <= 87 {
        let radius = (size * t / vec2<i32>(n)) / vec2<i32>(2);
        let local = p - (middle - radius);
        let extent = radius * 2;
        if any(local < vec2<i32>(0)) || any(local >= extent) { return wipe_sample(reversed, p); }
        let scale = (size * 65536) / extent;
        let pixel = wipe_sample(!reversed, (local * scale) >> vec2<u32>(16u));
        if kind <= 85 { return pixel; }
        let dst = wipe_sample(reversed, p);
        if all(pixel == wipe_sample(!reversed, vec2<i32>(0))) { return dst; }
        let a = u32((t * 100 / n) * 256 / 100);
        return ((pixel * a) >> vec3<u32>(8u)) + ((dst * (255u - a)) >> vec3<u32>(8u));
    }
    let distance = select(p.y, h - p.y, p.y >= middle.y);
    if kind <= 93 {
        let gradient = select(0, select(64, 256, kind % 2 == 1), kind >= 90);
        let slope = middle.y * 2;
        let edge = (w + slope + gradient) * t / n - gradient;
        let x = edge - select(slope - 2 * distance, 2 * distance, reversed);
        return wipe_edge(p, x, gradient, reversed);
    }
    let left = clamp((middle.x + middle.y) * t / n - middle.y + distance, 0, middle.x);
    return wipe_sample((p.x < left || p.x >= w - left) != reversed, p);
}

@fragment
fn fs_wipe(input: VertexOutput) -> @location(0) vec4<f32> {
    return pack_rgb(wipe_pixel(vec2<i32>(input.position.xy)));
}
