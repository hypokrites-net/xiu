// The cube's grid where a bounce lights it (ripple.rs): each ripple a quad lying on its face, seen
// through the camera. On it the face's grid of crossing lines, fixed to the box, about a quarter
// of the ball's diameter apart; each line as bright as the wave running out from the contact point
// makes it there (ripple.rs's `wave`, the same numbers): a few concentric crests, the first
// leading, weaker further out and later, gone within the ripple's life. Between the lines nothing
// is drawn. Each line is a thin core with a narrow glow, as wide in pixels at any distance, and
// the grid fades where its cells get too small on the screen. The lines' widths come from fwidth,
// taken first, in uniform control flow (WebGL2's GLSL ES 3.0 has it).

const TAU: f32 = 6.28318531;

struct Grid {
    // x: tan(half the vertical field of view), y: the surface's width over its height,
    // z: the camera's distance in front of the window, w: a line's half width in pixels
    camera: vec4<f32>,
    // the accent's colour (rgb, as the target takes it); w: the lines' brightest alpha
    colour: vec4<f32>,
    // the wave, in ball diameters: x its speed (a second), y the distance between crests at the
    // hit, z its growth a second, w how far it reaches
    wave: vec4<f32>,
    // x: the ripple's life (s), y: where the first crest starts, z: how fast the crests behind it
    // weaken, w: how many there are
    shape: vec4<f32>,
};

@group(0) @binding(0) var<uniform> grid: Grid;

struct Out {
    @builtin(position) position: vec4<f32>,
    // the place in the grid's cells (lines at whole numbers)
    @location(0) cells: vec2<f32>,
    // the place on the face from the contact point, in ball diameters
    @location(1) from_hit: vec2<f32>,
    // the ripple's age in seconds
    @location(2) age: f32,
};

@vertex
fn vs(
    @location(0) world: vec3<f32>,
    @location(1) cells: vec2<f32>,
    @location(2) from_hit: vec2<f32>,
    @location(3) age: f32,
) -> Out {
    let t = grid.camera.x;
    // the camera at z = -distance looking along +z; the depth only needs to stay in the view
    let w = world.z + grid.camera.z;
    var out: Out;
    out.position = vec4<f32>(world.x / (t * grid.camera.y), world.y / t, w * 0.5, w);
    out.cells = cells;
    out.from_hit = from_hit;
    out.age = age;
    return out;
}

// ripple.rs's `wave`: how bright the lines are `d` diameters out, `age` seconds after the hit
fn wave(d: f32, age: f32) -> f32 {
    let life = grid.shape.x;
    let start = grid.shape.y;
    let reach = grid.wave.w;
    let front = start + grid.wave.x * age;
    let lambda = grid.wave.y + grid.wave.z * age;
    let phase = (front - d) / lambda;
    let c = 0.5 + 0.5 * cos(TAU * phase);
    let crest = c * c;
    let behind = exp(-max(phase, 0.0) / grid.shape.z)
        * (1.0 - smoothstep(grid.shape.w - 0.5, grid.shape.w, phase));
    let ahead_off = min(phase, 0.0) / 0.18;
    let ahead = exp(-ahead_off * ahead_off);
    let centre = smoothstep(start * 0.5, start, d);
    let far = (1.0 - smoothstep(reach * 0.75, reach, d)) / (1.0 + 0.25 * d);
    let fade = 1.0 - smoothstep(0.2, life, age);
    let alive = step(0.0, age) * (1.0 - step(life, age));
    return crest * behind * ahead * centre * far * fade * alive;
}

@fragment
fn fs(input: Out) -> @location(0) vec4<f32> {
    let g = input.cells;
    let fw = max(fwidth(g), vec2<f32>(1e-5));
    // how far from the nearest line, in pixels, each way
    let px = abs(fract(g + 0.5) - 0.5) / fw;
    let half = grid.camera.w;
    let cores = vec2<f32>(1.0) - smoothstep(vec2<f32>(half - 0.5), vec2<f32>(half + 0.5), px);
    let glow_at = px / (half * 3.5 + 1.0);
    let glows = exp(-glow_at * glow_at);
    let core = max(cores.x, cores.y);
    let glow = max(glows.x, glows.y);
    // cells under about four pixels across fade out rather than shimmer
    let dense = 1.0 - smoothstep(0.17, 0.33, max(fw.x, fw.y));
    let b = wave(length(input.from_hit), input.age) * grid.colour.w;
    let alpha = clamp((core + 0.3 * glow) * b * dense, 0.0, 1.0);
    // the brightest crests run a little white
    let hot = clamp(b * core, 0.0, 1.0);
    let colour = mix(grid.colour.rgb, vec3<f32>(1.0), 0.45 * hot * hot);
    return vec4<f32>(colour * alpha, alpha);
}
