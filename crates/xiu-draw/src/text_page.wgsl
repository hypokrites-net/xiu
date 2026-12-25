struct Vertex {
    @builtin(position) position: vec4f,
    @location(0) texel: vec2f,
    @location(1) tint: vec4f,
    @location(2) @interpolate(flat) kind: u32,
    @location(3) @interpolate(flat) limits: vec4f,
    @location(4) @interpolate(flat) origin: vec2i,
}

@vertex fn vs(@builtin(vertex_index) index: u32, @location(0) origin: vec2f,
              @location(1) edges: vec4f, @location(2) atlas: vec4f,
              @location(3) tint: vec4f, @location(4) kind: u32) -> Vertex {
    let corner = vec2f(f32(index & 1u), f32(index >> 1u));
    let offset = mat2x2f(edges.xy, edges.zw) * corner;
    return Vertex(vec4f(origin + offset, 0, 1),
                  corner * atlas.zw, tint, kind,
                  vec4f(vec2f(0), atlas.zw - vec2f(1)), vec2i(atlas.xy));
}

@group(0) @binding(0) var mask: texture_2d<f32>;
@group(0) @binding(1) var colour: texture_2d<f32>;

override srgb_target: bool = false;

fn glyph_texel(v: Vertex) -> vec2i {
    // A rotated bitmap's far edge can land on an included pixel centre.
    // Never fetch the first texel of a neighbouring glyph in the atlas.
    // Texel and limits are glyph-local; the atlas origin is added after the clamp.
    return v.origin + vec2i(clamp(v.texel, v.limits.xy, v.limits.zw));
}

fn glyph_colour(v: Vertex) -> vec4f {
    return sample_glyph(v);
}
