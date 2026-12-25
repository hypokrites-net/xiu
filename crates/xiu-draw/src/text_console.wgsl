// One fullscreen triangle. The row scissor selects the pixels to replace.
@vertex fn clear_vs(@builtin(vertex_index) index: u32) -> @builtin(position) vec4f {
    let corner = vec2f(f32(index & 1u), f32(index >> 1u));
    return vec4f(corner * 4.0 - 1.0, 0.0, 1.0);
}

@fragment fn clear_fs() -> @location(0) vec4f {
    return vec4f(0.0);
}
