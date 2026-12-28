// One uniform slot per shape, the shapes of a draw one after the other. Coordinates are in
// local CSS pixels until the affine maps them into the render attachment's device pixels.
struct Paint {
    view: vec4f, // NDC scale, device-space top left of the shape relative to the target
    affine: vec4f,
    rect: vec4f, // width, height, antialias padding x/y
    options: vec4f, // mode, mask present, target origin relative to mask origin
    rx: vec4f,
    ry: vec4f,
    widths: vec4f,
    colors: array<vec4f, 4>, // premultiplied
    styles: vec4f, // top, right, bottom, left
    unused: array<vec4f, 4>, // a slot has 256 bytes
};
@group(0) @binding(0) var<uniform> paints: array<Paint, 64>;
var<private> paint: Paint;
@group(1) @binding(0) var picture: texture_2d<f32>;
@group(1) @binding(1) var clip: texture_2d<f32>;
@group(1) @binding(2) var image_filter: sampler;

const ROUNDED: u32 = 1;
const RING: u32 = 2;
const SIDES: u32 = 3;
const IMAGE: u32 = 4;
const CLIP: u32 = 5;
const STYLED_BORDER: u32 = 7;

// Shape::border encodes solid as 0.
const DOTTED: u32 = 1;
const DASHED: u32 = 2;
const DOUBLE: u32 = 3;
const GROOVE: u32 = 4;
const RIDGE: u32 = 5;
const INSET: u32 = 6;
const OUTSET: u32 = 7;

struct Vertex {
    @builtin(position) pos: vec4f,
    @location(0) local: vec2f,
    @location(1) @interpolate(flat) tint: vec4f,
    @location(2) @interpolate(flat) slot: u32,
};

@vertex fn vs(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> Vertex {
    // A border that is drawn by its sides is alone in its draw. Otherwise each instance is a shape.
    let sides = u32(paints[0].options.x) == SIDES;
    let slot = select(instance, 0u, sides);
    let side = select(0u, instance, sides);
    paint = paints[slot];
    let uv = vec2f(f32(vertex & 1u), f32(vertex >> 1u));
    let size = paint.rect.xy;
    var local = uv * size + (2. * uv - 1.) * paint.rect.zw;
    if u32(paint.options.x) == SIDES {
        // The strip contains two adjacent outer corners then the corresponding
        // inner corners. The four instances share identical miter vertices.
        let outer = array<vec2f,4>(vec2f(0.),vec2f(size.x,0.),size,vec2f(0.,size.y));
        // Opposite widths can exhaust either axis. Collapse that span so
        // the strips meet without folding over or leaving the border box.
        let low = min(paint.widths.wx, size);
        let high = max(size - paint.widths.yz, low);
        let point = outer[(side + (vertex & 1u)) % 4u];
        local = select(point, clamp(point, low, high), vertex >= 2u);
    }
    let pixel = paint.view.zw + paint.affine.xy * local.x + paint.affine.zw * local.y;
    var out: Vertex;
    out.pos = vec4f(pixel * paint.view.xy + vec2f(-1.,1.), 0., 1.);
    out.local = local;
    out.tint = paint.colors[side];
    out.slot = slot;
    return out;
}

// Signed distance (positive inside) to a corner's limiting ellipse, in its
// outer quadrant. The implicit ellipse divided by its gradient has unit slope
// at the outline. Outside that quadrant the straight box edges set the limit.
fn corner(q: vec2f, radius: vec2f, edge: f32) -> f32 {
    if all(radius > vec2f(0.)) && all(q > vec2f(0.)) {
        let p = q / radius;
        let len = length(p);
        let gradient = length(p / (max(len, 1e-8) * radius));
        return min(edge, (1.-len) / max(gradient, 1e-8));
    }
    return edge;
}

fn distance_to_box(p: vec2f, size: vec2f, rx: vec4f, ry: vec4f) -> f32 {
    let edges = min(p, size-p);
    var edge = min(edges.x, edges.y);
    let tl = vec2f(rx.x,ry.x);
    let tr = vec2f(rx.y,ry.y);
    let br = vec2f(rx.z,ry.z);
    let bl = vec2f(rx.w,ry.w);
    edge = corner(tl-p,tl,edge);
    edge = corner(tr-vec2f(size.x-p.x,p.y),tr,edge);
    edge = corner(br-(size-p),br,edge);
    edge = corner(bl-vec2f(p.x,size.y-p.y),bl,edge);
    return edge;
}

fn coverage(d: f32) -> f32 {
    let device_pixel = length(vec2f(dpdx(d), dpdy(d)));
    return clamp(0.5 + d / max(device_pixel, 1e-8), 0., 1.);
}

// At a given inward distance from the horizontal edge, how far from the
// vertical edge does the quarter ellipse start?
fn corner_inset(y: f32, rx: f32, ry: f32) -> f32 {
    if ry <= 0. { return 0.; }
    let t = clamp(1. - y / ry, 0., 1.);
    return rx * (1. - sqrt(1. - t * t));
}

// Intersect a local horizontal span with one pair of device-pixel edges.
fn cut_span(span: vec2f, slope: f32, offset: f32) -> vec2f {
    if slope == 0. {
        return select(span, vec2f(1., 0.), abs(offset) > 0.5);
    }
    let ends = (vec2f(-0.5, 0.5) - offset) / slope;
    return vec2f(max(span.x, min(ends.x, ends.y)), min(span.y, max(ends.x, ends.y)));
}

// Opposite sides of a narrow shape can fall inside the same derivative quad:
// both centers then see the same signed distance even as the shape crosses both
// pixels. Integrate horizontal slices over just the local y interval shared by
// the shape and pixel. Each slice clips the ellipse and the transformed pixel
// analytically in x. Four-point Gauss-Legendre quadrature integrates in y.
fn thin_coverage(p: vec2f, size: vec2f, rx: vec4f, ry: vec4f, footprint: vec2f) -> f32 {
    let y0 = max(p.y - 0.5 * footprint.y, 0.);
    let height = max(0., min(p.y + 0.5 * footprint.y, size.y) - y0);
    let sample_y = vec4f(0.06943184, 0.33000948, 0.66999052, 0.93056816);
    let weight = vec4f(0.17392742, 0.32607258, 0.32607258, 0.17392742);
    var width = 0.;
    for (var i = 0u; i < 4u; i++) {
        let y = y0 + height * sample_y[i];
        let left = max(corner_inset(y, rx.x, ry.x), corner_inset(size.y - y, rx.w, ry.w));
        let right = max(corner_inset(y, rx.y, ry.y), corner_inset(size.y - y, rx.z, ry.z));
        var span = vec2f(left, size.x - right) - p.x;
        let offset = paint.affine.zw * (y - p.y);
        span = cut_span(span, paint.affine.x, offset.x);
        span = cut_span(span, paint.affine.y, offset.y);
        width += weight[i] * max(span.y - span.x, 0.);
    }
    let det = paint.affine.x * paint.affine.w - paint.affine.y * paint.affine.z;
    return clamp(width * height * abs(det), 0., 1.);
}

fn box_coverage(p: vec2f, size: vec2f, rx: vec4f, ry: vec4f) -> f32 {
    let footprint = abs(dpdx(p)) + abs(dpdy(p));
    let sdf = coverage(distance_to_box(p, size, rx, ry));
    let axis_aligned = all(paint.affine.yz == vec2f(0.)) || all(paint.affine.xw == vec2f(0.));
    if axis_aligned && all(rx * ry == vec4f(0.)) {
        let overlap = min(p + 0.5 * footprint, size) - max(p - 0.5 * footprint, vec2f(0.));
        let fraction = clamp(overlap / max(footprint, vec2f(1e-30)), vec2f(0.), vec2f(1.));
        return fraction.x * fraction.y;
    }
    if any(size <= 2. * footprint) {
        return thin_coverage(p, size, rx, ry, footprint);
    }
    return sdf;
}

// CSS Backgrounds 3 §4.2. Each intermediate band follows its own inset
// ellipse, including corners where one inner radius has collapsed to zero.
fn inset_coverage(p: vec2f, fraction: f32) -> f32 {
    let w = paint.widths * fraction;
    let size = paint.rect.xy - w.wx - w.yz;
    if any(size <= vec2f(0.)) { return 0.; }
    return box_coverage(p - w.wx, size, max(vec4f(0.), paint.rx - w.wyyw),
                        max(vec4f(0.), paint.ry - w.xxzz));
}

// Arc length from a straight side's tangent to angle t on the centre
// ellipse. Simpson's rule is exact for circular corners.
fn arc(r: vec2f, t: f32) -> f32 {
    let mid = length(r * vec2f(cos(0.5*t), sin(0.5*t)));
    let end = length(r * vec2f(cos(t), sin(t)));
    return t * (r.x + 4.*mid + end) / 6.;
}

// Angle along the centre line from a side's tangent to the join.
// At the join, distances to the adjacent edges divided by their widths
// are equal. On the ellipse, solve a*(1-sin(t)) = b*(1-cos(t)).
fn join_angle(r: vec2f, widths: vec2f) -> f32 {
    if any(r <= vec2f(0.)) { return 0.; }
    if widths.x == 0. { return 1.57079633; }
    let ab = r / widths;
    return atan2(ab.y, ab.x) + asin(clamp((ab.x - ab.y) / length(ab), -1., 1.));
}

// Rotate each side's coordinates so x runs clockwise and y points inward.
// Fit whole periods between joins for symmetrical ends. A period spans
// roughly two widths for dots, five for square-ended dashes.
fn pattern(edge: vec4f, side: u32, dots: bool, pixel: f32) -> f32 {
    let prev = (side + 3u) % 4u;
    let next = (side + 1u) % 4u;
    let vertical = (side & 1u) != 0u;
    let along = select(paint.rx, paint.ry, vertical);
    let across = select(paint.ry, paint.rx, vertical);
    let w = paint.widths[side];
    let adjacent = vec2f(paint.widths[prev], paint.widths[next]);
    let tangent = vec2f(along[side], along[next]);
    let rx = max(tangent - 0.5 * adjacent, vec2f(0.));
    let ry = max(vec2f(across[side], across[next]) - 0.5 * w, vec2f(0.));
    let start = vec2f(rx.x, ry.x);
    let end = vec2f(rx.y, ry.y);
    let joins = vec2f(join_angle(start, vec2f(adjacent.x, w)), join_angle(end, vec2f(adjacent.y, w)));
    let arcs = vec2f(arc(start, joins.x), arc(end, joins.y));
    var inset = select(vec2f(0.), rx, ry > vec2f(0.)) + 0.5 * adjacent;
    if dots {
        // Leave room for a whole dot against a square open end.
        inset = select(inset, vec2f(0.5 * w), (adjacent == vec2f(0.)) & (rx * ry == vec2f(0.)));
    }
    let x = vec2f(edge[prev], edge[next]) - inset;
    let span = select(paint.rect.x, paint.rect.y, vertical) - inset.x - inset.y + arcs.x + arcs.y;
    if !dots && span < 5.*w { return 1.; } // One short dash.
    var s = arcs.x + x.x;
    let right = x.y < x.x;
    let r = select(start, end, right);
    let dx = -min(x.x, x.y);
    if dx > 0. && all(r > vec2f(0.)) {
        let q = vec2f(dx, r.y + 0.5*w - edge[side]);
        let t = atan2(q.x / r.x, max(0., q.y / r.y));
        let distance = arc(r, t);
        s = select(arcs.x - distance, span - arcs.y + distance, right);
    }
    let count = max(1., round(span / (w * select(5., 2., dots))));
    let pitch = max(w, span / count);
    let nearest = select(clamp(round(s / pitch), 0., count) * pitch, 0.5*span, span < w);
    var distance = 0.3*pitch - abs(s - nearest);
    if dots {
        // Measure in the plane, so even on tight bends dots stay round.
        let pos = vec2f(nearest, span-nearest) - arcs;
        let i = select(0u, 1u, pos.y < pos.x);
        var centre = vec2f(pos[i], 0.5*w);
        if pos[i] < 0. && arcs[i] > 0. {
            let radius = vec2f(rx[i], ry[i]);
            // Invert the arc length, with one Newton step for ellipses.
            let estimate = -pos[i] * joins[i] / arcs[i];
            let slope = length(radius * vec2f(cos(estimate), sin(estimate)));
            let t = clamp(estimate - (arc(radius, estimate) + pos[i]) / slope, 0., joins[i]);
            centre = vec2f(0., 0.5*w) + radius * vec2f(-sin(t), 1.-cos(t));
        }
        distance = 0.5*w - length(vec2f(x[i], edge[side]) - centre);
    }
    return clamp(0.5 + distance / pixel, 0., 1.);
}

// Inside a rounded corner, only its adjacent sides compete. An unusually
// wide opposite border can otherwise win the width-weighted comparison.
fn border_side(edge: vec4f) -> u32 {
    let d = select(vec4f(1e30), edge / max(paint.widths, vec4f(1e-20)), paint.widths > vec4f(0.));
    var side = 0u;
    for (var i = 0u; i < 4u; i++) {
        let x = select(3u, 1u, i == 1u || i == 2u);
        let y = select(0u, 2u, i >= 2u);
        if edge[x] < paint.rx[i] && edge[y] < paint.ry[i] && (d[x] < 1e30 || d[y] < 1e30) {
            return select(x, y, d[y] < d[x]);
        }
        if d[i] < d[side] { side = i; }
    }
    return side;
}

fn border(p: vec2f, outer: f32, inner: f32) -> vec4f {
    // Evaluate derivatives before selecting a per-pixel side. The uniform
    // tests avoid evaluating bands absent from this border.
    let pixel = max(1e-8, sqrt(abs(dpdx(p.x)*dpdy(p.y) - dpdx(p.y)*dpdy(p.x))));
    var gap = 0.;
    if any(paint.styles == vec4f(f32(DOUBLE))) {
        gap = inset_coverage(p, 1./3.) - inset_coverage(p, 2./3.);
    }
    var mid = inner;
    if any(paint.styles == vec4f(f32(GROOVE))) || any(paint.styles == vec4f(f32(RIDGE))) {
        mid = inset_coverage(p, 0.5);
    }
    let alpha = max(0., outer - inner);
    if alpha == 0. { return vec4f(0.); }
    let edge = vec4f(p.y, paint.rect.x-p.x, paint.rect.y-p.y, p.x);
    let side = border_side(edge);
    let tint = paint.colors[side];
    let style = u32(paint.styles[side]);
    if style == DOUBLE { return tint * clamp(alpha - gap, 0., alpha); }
    if style == DOTTED || style == DASHED {
        if paint.widths[side] == 0. { return vec4f(0.); }
        let ink = pattern(edge, side, style == DOTTED, pixel);
        return tint * select(alpha * ink, min(alpha, ink), style == DOTTED);
    }
    if style >= GROOVE {
        // Light from the upper left. Blend premultiplied colours toward
        // black or white without changing the source alpha.
        let light = (side == 0u || side == 3u) == (style == RIDGE || style == OUTSET);
        let dark = vec4f(tint.rgb * (2./3.), tint.a);
        let bright = vec4f(dark.rgb + tint.a / 3., tint.a);
        let band = select(0., clamp(mid - inner, 0., alpha), style < INSET);
        let highlight = select(band, alpha - band, light);
        return dark * (alpha - highlight) + bright * highlight;
    }
    return tint * alpha;
}

@fragment fn fs(in: Vertex) -> @location(0) vec4f {
    paint = paints[in.slot];
    let mode = u32(paint.options.x);
    var color = in.tint;
    if mode == IMAGE {
        // Clipping the quad to different tiles can round an interpolated UV to
        // opposite sides of a nearest-texel boundary. Invert the affine at the
        // pixel centre instead. Singular shapes are culled before encoding.
        let p = in.pos.xy - paint.view.zw;
        let m = paint.affine;
        let local = vec2f(m.w*p.x - m.z*p.y, m.x*p.y - m.y*p.x) / (m.x*m.w - m.y*m.z);
        // A layer can fill just a part of its surface. The widths of an image hold that part.
        color *= textureSampleLevel(picture, image_filter, local/paint.rect.xy*paint.widths.xy, 0.);
    } else if mode == STYLED_BORDER {
        let outer = box_coverage(in.local, paint.rect.xy, paint.rx, paint.ry);
        color = border(in.local, outer, inset_coverage(in.local, 1.));
    } else if mode == ROUNDED || mode == RING || mode == CLIP {
        var alpha = box_coverage(in.local, paint.rect.xy, paint.rx, paint.ry);
        let inner = paint.rect.xy - paint.widths.wx - paint.widths.yz;
        if mode == RING && all(inner > vec2f(0.)) {
            let rx = max(vec4f(0.), paint.rx - paint.widths.wyyw);
            let ry = max(vec4f(0.), paint.ry - paint.widths.xxzz);
            let hole = box_coverage(in.local-paint.widths.wx, inner, rx, ry);
            alpha = max(0., alpha - hole);
        }
        color *= alpha;
    }
    if paint.options.y != 0. {
        let texel = vec2i(in.pos.xy) + vec2i(paint.options.zw);
        // Explicit bounds also handle GL's unspecified out-of-range texelFetch.
        if any(texel < vec2i(0)) || any(texel >= vec2i(textureDimensions(clip))) {
            return vec4f(0.);
        }
        let mask = textureLoad(clip, texel, 0).r;
        if mode == CLIP {
            // Intersect coverage, so repeating a fractional edge leaves it unchanged.
            // For distinct edges in one pixel this is an upper bound on their overlap.
            return vec4f(min(color.r, mask));
        }
        color *= mask;
    }
    return color;
}
