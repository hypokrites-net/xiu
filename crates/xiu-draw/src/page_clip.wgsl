@group(1) @binding(0) var clip_mask: texture_2d<f32>;
// Attachment origin minus mask origin in device pixels; z is 1 when masked.
@group(1) @binding(1) var<uniform> clip: vec4i;

@fragment fn fs(v: Vertex) -> @location(0) vec4f {
    let colour = glyph_colour(v);
    if clip.z == 0 { return colour; }
    let p = vec2i(v.position.xy) + clip.xy;
    if any(p < vec2i(0)) || any(p >= vec2i(textureDimensions(clip_mask))) {
        return vec4f(0);
    }
    return vec4f(colour.rgb, colour.a * textureLoad(clip_mask, p, 0).r);
}
