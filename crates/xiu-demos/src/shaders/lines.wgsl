// Thin lines flat on the screen (lines.rs): each vertex in clip space with its colour, drawn alpha
// blended.

struct Out {
    @builtin(position) position: vec4<f32>,
    @location(0) colour: vec4<f32>,
};

@vertex
fn vs(@location(0) position: vec2<f32>, @location(1) colour: vec4<f32>) -> Out {
    var out: Out;
    out.position = vec4<f32>(position, 0.0, 1.0);
    out.colour = colour;
    return out;
}

@fragment
fn fs(input: Out) -> @location(0) vec4<f32> {
    return input.colour;
}
