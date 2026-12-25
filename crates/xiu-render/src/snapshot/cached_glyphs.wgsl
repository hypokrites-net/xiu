struct Vertex {
    @builtin(position) position: vec4f,
    @location(0) texel: vec2f,
    @location(1) @interpolate(flat) colour: u32,
}

@vertex fn vs(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32,
              @location(0) origin: vec2u) -> Vertex {
    let corners = array(vec2f(0,0), vec2f(1,0), vec2f(0,1),
                        vec2f(0,1), vec2f(1,0), vec2f(1,1));
    let uv = corners[vertex];
    return Vertex(vec4f(f32(instance) + uv.x - 1, 1 - 2 * uv.y, 0, 1),
                  vec2f(origin) + uv * vec2f(16,8), instance);
}

@group(0) @binding(0) var mask_atlas: texture_2d<f32>;
@group(0) @binding(1) var colour_atlas: texture_2d<f32>;

@fragment fn fs(v: Vertex) -> @location(0) vec4f {
    let at = vec2i(v.texel);
    if v.colour == 1u { return textureLoad(colour_atlas, at, 0); }
    return vec4f(1, 1, 1, textureLoad(mask_atlas, at, 0).r);
}
