@group(0) @binding(0) var previous: texture_2d<f32>;
@group(0) @binding(1) var linear_sampler: sampler;

struct Vertex {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
}

@vertex fn vs(@builtin(vertex_index) index: u32) -> Vertex {
    let uv = vec2f(f32(index & 1u), f32(index >> 1u));
    return Vertex(vec4f(uv * vec2f(2, -2) + vec2f(-1, 1), 0, 1), uv);
}

@fragment fn fs(v: Vertex) -> @location(0) vec4f {
    // Sample midway between the four source centres. A dimension already
    // reduced to one texel is clamped by the sampler throughout the chain.
    let size = textureDimensions(previous);
    let reduced = vec2f(max(size / 2u, vec2u(1u)));
    let uv = (floor(v.uv * reduced) * 2. + 1.) / vec2f(size);
    return textureSampleLevel(previous, linear_sampler, uv, 0.);
}
