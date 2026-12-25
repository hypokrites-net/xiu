// Letters as shapes, under any matrix. Each instance is one thing of a picture: a box of one
// colour, a letter from its outline, or a letter that has only a bitmap. The matrix takes the
// picture's pixels to the target, and what a pixel of the target shows is reckoned here from where
// that pixel lies in the letter's own pixels, and how large it is there, by the matrix backwards:
// nothing is made for one size, and nothing hangs on how a graphics card rounds what it hands from
// a corner to a pixel.
//
// A shape. The outline is straight pieces (outline.rs lays them in bands, top to bottom), and a
// pixel takes the share of its area that lies inside the outline: for each piece the area between
// it and the pixel's right edge, with the sign of the way the piece runs. That is exact, whatever
// the size, for a pixel that is a box in the letter's pixels (a picture stretched in width and
// height, each on its own); turned or slanted, the pixel is taken as the box of the same area.
//
// A bitmap (a colour emoji, a letter of a bitmap font, a sign Xiu draws itself) is averaged over
// the pixel's area when it is drawn smaller, and blended between its texels when larger. At its
// own size it comes out texel for texel.

struct Look {
    // the picture's pixels to clip space
    matrix: mat4x4f,
    // how far past its box a shape is drawn, across and down, in the picture's pixels: the reach
    // of one pixel of the target there; and how far colours are blended as light (0: as levels)
    margin: vec4f,
    // the target's pixels back to the picture's
    back: mat3x3f,
}

struct Vertex {
    @builtin(position) position: vec4f,
    // where it lies in the picture: left, top, width, height
    @location(0) @interpolate(flat) rect: vec4f,
    @location(1) @interpolate(flat) tint: vec4f,
    // the part of the letter's box that is drawn: left, top, width, height
    @location(2) @interpolate(flat) part: vec4f,
    // a shape: where its bands start in the store, how many, the first one's top and one's
    // height; a bitmap: its place in the atlas; a stroke: 1 for each way its edges are smooth
    @location(3) @interpolate(flat) data: vec4f,
    // 0 a box, 1 a bitmap of coverage, 2 a bitmap in colour, 3 a shape, 4 a shape that joins its
    // neighbours at the edges of its box, 5 a stroke
    @location(4) @interpolate(flat) kind: u32,
}

@group(0) @binding(0) var<uniform> look: Look;
@group(0) @binding(1) var outlines: texture_2d<f32>;
@group(0) @binding(2) var mask: texture_2d<f32>;
@group(0) @binding(3) var colour: texture_2d<f32>;

// What the colours are turned into: 0 kept as given; 1 a bitmap's colours from sRGB to light (the
// tints are light already); 2 every colour between its level and its square, as `look` says: the
// square is how the tube's switch reckons light from levels.
override light: u32 = 0u;

@vertex fn vs(@builtin(vertex_index) index: u32, @location(0) rect: vec4f, @location(1) part: vec4f,
              @location(2) tint: vec4f, @location(3) data: vec4f, @location(4) kind: u32) -> Vertex {
    let corner = vec2f(f32(index & 1u), f32(index >> 1u));
    // A shape's edge is smooth past its box, and so is a stroke's. Everything else ends where its
    // box does: two that touch share the edge, and each pixel there belongs to one of them.
    var open = vec2f(f32(kind == 3u));
    if kind == 5u {
        open = data.xy;
    }
    let place = rect.xy + corner * rect.zw + (corner * 2. - 1.) * look.margin.xy * open;
    return Vertex(look.matrix * vec4f(place, 0, 1), rect, tint, part, data, kind);
}

fn lit(rgb: vec3f) -> vec3f {
    if light == 2u {
        return rgb * mix(vec3f(1.), rgb, look.margin.z);
    }
    return rgb;
}

fn texel_lit(rgb: vec3f) -> vec3f {
    if light == 1u {
        return select(pow((rgb + 0.055) / 1.055, vec3f(2.4)), rgb / 12.92, rgb <= vec3f(0.04045));
    }
    return lit(rgb);
}

// The store is 1024 texels wide.
fn stored(index: u32) -> vec4f {
    return textureLoad(outlines, vec2u(index & 1023u, index >> 10u), 0);
}

// The share of the box `half` about `at` that lies inside the outline and inside the letter's box.
// Of a letter that joins its neighbours, the share of what lies in its box alone: the ink runs on
// past the edge there.
fn shape_cover(at: vec2f, half: vec2f, part: vec4f, data: vec4f, joins: bool) -> f32 {
    let lo = max(at - half, part.xy);
    let hi = min(at + half, part.xy + part.zw);
    if hi.x <= lo.x || hi.y <= lo.y {
        return 0.;
    }
    let wide = hi.x - lo.x;
    let start = u32(data.x);
    let bands = i32(data.y);
    let first = clamp(i32(floor((lo.y - data.z) / data.w)), 0, bands - 1);
    let last = clamp(i32(floor((hi.y - data.z) / data.w)), 0, bands - 1);
    var sum = 0.;
    for (var band = first; band <= last; band++) {
        let entry = stored(start + u32(band));
        let begin = u32(entry.x);
        let count = u32(entry.y);
        for (var i = 0u; i < count; i++) {
            // a piece from (x, y) to (z, w); none lies level
            let piece = stored(begin + i);
            let ya = clamp(piece.y, lo.y, hi.y);
            let yb = clamp(piece.w, lo.y, hi.y);
            let slope = (piece.z - piece.x) / (piece.w - piece.y);
            // how far the piece is from the box's right edge where it enters and leaves
            let ua = hi.x - (piece.x + (ya - piece.y) * slope);
            let ub = hi.x - (piece.x + (yb - piece.y) * slope);
            let low = min(ua, ub);
            let high = max(ua, ub);
            let cl = clamp(low, 0., wide);
            let ch = clamp(high, 0., wide);
            let span = high - low;
            // the box's width to the right of the piece, added up along it
            let area = 0.5 * (ch - cl) * (ch + cl) + wide * max(high - max(low, wide), 0.);
            var mean = cl;
            if span > 0.000001 {
                mean = area / span;
            }
            sum += (yb - ya) * mean;
        }
    }
    let whole = select(4. * half.x * half.y, wide * (hi.y - lo.y), joins);
    return min(abs(sum) / whole, 1.);
}

// The share of the box `half` about `at` that lies in a stroke of `size`, along each way its edges
// are smooth: a line thinner than a pixel is there as faint as it is thin, and never lost.
fn stroke_cover(at: vec2f, half: vec2f, size: vec2f, open: vec2f) -> f32 {
    let over = max(min(at + half, size) - max(at - half, vec2f(0.)), vec2f(0.));
    let share = mix(vec2f(1.), over / (2. * half), open);
    return share.x * share.y;
}

// One texel of a bitmap as light times cover, and cover: `spot` in the letter's own texels.
fn texel(kind: u32, origin: vec2i, spot: vec2i) -> vec4f {
    if kind == 1u {
        return vec4f(textureLoad(mask, origin + spot, 0).r);
    }
    let c = textureLoad(colour, origin + spot, 0);
    return vec4f(texel_lit(c.rgb) * c.a, c.a);
}

// The bitmap's mean over the box `half` about `at`, never less than one texel wide and high: at
// its own size the texel itself, larger a blend of the texels about, smaller their mean.
fn bitmap(kind: u32, at: vec2f, half: vec2f, part: vec4f, data: vec4f) -> vec4f {
    let origin = vec2i(data.xy);
    let reach = max(half, vec2f(0.5));
    let lo = at - reach;
    let hi = at + reach;
    let first = vec2i(floor(lo + 0.0001));
    // at most 24 texels each way: a picture pressed further than that keeps what they give
    let count = clamp(vec2i(ceil(hi - 0.0001)) - first, vec2i(1), vec2i(24));
    let edge = vec2i(part.xy);
    let limit = vec2i(part.xy + part.zw) - vec2i(1);
    var sum = vec4f(0.);
    var weight = 0.;
    for (var j = 0; j < count.y; j++) {
        let y = first.y + j;
        let high = min(f32(y) + 1., hi.y) - max(f32(y), lo.y);
        for (var i = 0; i < count.x; i++) {
            let x = first.x + i;
            let share = max(high, 0.) * max(min(f32(x) + 1., hi.x) - max(f32(x), lo.x), 0.);
            // past the letter's own texels the nearest of them: a line that runs to the box's
            // edge runs on into the next box
            sum += share * texel(kind, origin, clamp(vec2i(x, y), edge, limit));
            weight += share;
        }
    }
    return sum / max(weight, 0.000001);
}

@fragment fn fs(v: Vertex) -> @location(0) vec4f {
    if v.kind == 0u {
        return vec4f(lit(v.tint.rgb) * v.tint.a, v.tint.a);
    }
    // the pixel's middle in the picture, then in the letter's own box, and how that changes from
    // one pixel to the next
    let raw = look.back * vec3f(v.position.xy, 1.);
    let place = raw.xy / raw.z;
    let scale = v.part.zw / max(v.rect.zw, vec2f(0.001));
    let at = v.part.xy + (place - v.rect.xy) * scale;
    let across = (look.back[0].xy - place * look.back[0].z) / raw.z * scale;
    let down = (look.back[1].xy - place * look.back[1].z) / raw.z * scale;
    // The pixel in the letter's own pixels: the box about it, made as large as the pixel is
    // there (the same box when the picture is only stretched).
    var half = 0.5 * (abs(across) + abs(down));
    let area = abs(across.x * down.y - across.y * down.x);
    half = max(half * sqrt(area / max(4. * half.x * half.y, 0.000000000001)), vec2f(0.0001));
    if v.kind == 2u {
        return bitmap(v.kind, at, half, v.part, v.data);
    }
    var cover = v.tint.a;
    if v.kind == 1u {
        cover *= bitmap(v.kind, at, half, v.part, v.data).a;
    } else if v.kind == 5u {
        cover *= stroke_cover(at, half, v.part.zw, v.data.xy);
    } else {
        cover *= shape_cover(at, half, v.part, v.data, v.kind == 4u);
    }
    return vec4f(lit(v.tint.rgb) * cover, cover);
}
