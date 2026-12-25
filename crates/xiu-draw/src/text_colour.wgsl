{
    if v.kind == 0u { return v.tint; }
    let texel = glyph_texel(v);
    if v.kind == 1u {
        return vec4f(v.tint.rgb, textureLoad(mask, texel, 0).r * v.tint.a);
    }
    let c = textureLoad(colour, texel, 0);
    if srgb_target {
        let rgb = select(pow((c.rgb + 0.055) / 1.055, vec3f(2.4)), c.rgb / 12.92, c.rgb <= vec3f(0.04045));
        return vec4f(rgb, c.a);
    }
    return c;
}
