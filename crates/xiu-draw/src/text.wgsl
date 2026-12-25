struct Vertex {
    @builtin(position) position: vec4f,
    @location(0) texel: vec2f,
    @location(1) tint: vec4f,
    @location(2) @interpolate(flat) kind: u32,
    @location(3) @interpolate(flat) origin: vec2i,
}

@vertex fn vs(@builtin(vertex_index) index: u32, @location(0) rect: vec4f,
              @location(1) atlas: vec4f, @location(2) tint: vec4f, @location(3) kind: u32) -> Vertex {
    let corner = vec2f(f32(index & 1u), f32(index >> 1u));
    return Vertex(vec4f(rect.xy + corner * rect.zw, 0, 1),
                  corner * atlas.zw, tint, kind, vec2i(atlas.xy));
}

@group(0) @binding(0) var mask: texture_2d<f32>;
@group(0) @binding(1) var colour: texture_2d<f32>;

override srgb_target: bool = false;

fn glyph_texel(v: Vertex) -> vec2i {
    // Round locally so atlas placement cannot change a scaled sample.
    return v.origin + vec2i(v.texel);
}
