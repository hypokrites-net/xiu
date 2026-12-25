// The text of a tab switched on or off as an old tube television does it, drawn over the
// finished picture of the tab (the console's pixels) in place of the panel's own pass. What a
// moment looks like is given from outside (tube.rs); nothing here knows the time, and nothing is
// random: every unevenness is the picture's own, and where the shaking beam stands is given too.
//
// Only sums, products, quotients and square roots are reckoned here, no powers, logarithms or
// waves of the graphics card's own: those differ from card to card in their last digits, and a
// picture of even greys shows that in every tenth pixel.
//
// Two passes while it moves. `columns` adds up the light of each column of the picture into one
// row. `fs` draws the lit area from it: while that is low, each of its columns shows the light
// of the whole column of the picture, so the line is bright where the text is dense; as it
// grows, the picture itself comes through, pressed into the lit area.

struct Panel {
    projection: mat4x4<f32>,
    model: mat4x4<f32>,
}

struct Tube {
    // the panel's size in pixels
    size: vec2f,
    // half the lit area's width and height, as a share of the panel's (0.5: all of it)
    half: vec2f,
    // the picture's brightness, as a level (1: as it is)
    gain: f32,
    // the dim ground of the line: the least level of the lit area (0: black stays black)
    ground: f32,
    // how deep the scan lines are (0: none), and one's height in rows of the picture
    scan: f32,
    pitch: f32,
    // where the brighter band is, from the picture's top (0) to its bottom (1), and how much
    // brighter
    band: f32,
    band_gain: f32,
    // the glow around the lit area (0: none), and how far it reaches in pixels
    glow: f32,
    halo: f32,
    // the electron beam's dot in the middle (0: none), its core's and its ring's reach in pixels
    beam: f32,
    beam_core: f32,
    beam_ring: f32,
    // how much of what is behind the lit area is covered (the scheme is dimmed under the text)
    dim: f32,
    // 1 on a target that takes linear light
    linear: f32,
    // how much of the lit area is there at all (0: only the beam)
    fade: f32,
    // how much of the lit area is the picture itself (0: only the light of its columns)
    picture: f32,
    // how much the scale of the pressed light is bent: the power the mean light is shown at
    // (1: as it is, 0.5: its root)
    bend: f32,
    // how far the line's light has fallen from its brightest to the light kept (0 to 1)
    low: f32,
    // The beam while the circuits come up, or the supply falls away: all 0 is the steady beam.
    // How many times what the picture is too large it is darker.
    darker: f32,
    // how many crests of the oscillator's wave lie between the panel's top and its bottom
    hunt_rows: f32,
    // 1 while `pressed` is this frame's picture, drawn from the letters' shapes where the lit
    // area lies in the panel (without what the high voltage adds); 0: there is none
    shapes: f32,
    // how far the beam stands off the middle, in pixels
    off: vec2f,
    // how much too large the picture is with the high voltage under its mark: a dark picture,
    // and what a picture of full light adds
    swell: vec2f,
    // the oscillator's wave and the hum's bend, which shift the rows sideways: each is two
    // waves a quarter turn apart, in pixels
    hunt: vec2f,
    hum: vec2f,
}

struct Vertex {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
    // the mean light of the picture's densest place, as wide as one pixel of the lit area shows
    @location(1) @interpolate(flat) densest: f32,
    // how much too large this picture is: the more light it has, the more
    @location(2) @interpolate(flat) swell: f32,
}

@group(0) @binding(0) var<uniform> panel: Panel;
@group(0) @binding(1) var console: texture_2d<f32>;
@group(0) @binding(2) var<uniform> tube: Tube;
@group(0) @binding(3) var columns: texture_2d<f32>;
// The picture pressed, as colour times cover: each pixel the mean of the piece it stands for.
@group(0) @binding(4) var pressed: texture_2d<f32>;

// The picture's levels as light, and light as the target's levels.
fn to_light(levels: vec3f) -> vec3f {
    return mix(levels * levels, levels, tube.linear);
}

fn from_light(light: vec3f) -> vec3f {
    return mix(sqrt(light), light, tube.linear);
}

// The pressed picture's numbers as light. Where the target takes levels, a level `x` was written
// as `x` times a mix of 1 and `x`, by `even` (outline.wgsl): that backwards, and its square.
fn pressed_light(written: vec3f, even: f32) -> vec3f {
    let plain = 1. - even;
    let levels = 2. * written / max(plain + sqrt(plain * plain + 4. * even * written), vec3f(0.000001));
    return mix(levels * levels, written, tube.linear);
}

@vertex fn vs_columns(@builtin(vertex_index) index: u32) -> @builtin(position) vec4f {
    return vec4f(f32(index & 1u) * 2. - 1., f32(index >> 1u) * 2. - 1., 0, 1);
}

// One pixel for each column of the picture: the mean light of all its rows (and how much of it
// is covered), kept on a bent scale so that one lit pixel in a column is still told from none.
@fragment fn fs_columns(@builtin(position) at: vec4f) -> @location(0) vec4f {
    let size = vec2i(textureDimensions(console));
    let column = clamp(i32(at.x), 0, size.x - 1);
    var sum = vec4f(0.);
    for (var row = 0; row < size.y; row++) {
        let here = textureLoad(console, vec2i(column, row), 0);
        sum += vec4f(to_light(here.rgb), here.a);
    }
    return sqrt(sqrt(sum / f32(size.y)));
}

// The mean light of the picture's columns about `x`, `wide` columns of it.
fn column_light(x: f32, wide: f32) -> vec4f {
    let limit = i32(textureDimensions(columns).x) - 1;
    let taps = clamp(i32(ceil(wide)), 1, 16);
    var sum = vec4f(0.);
    for (var tap = 0; tap < taps; tap++) {
        // between two columns, by hand: every graphics card then gives the same picture
        let at = x + ((f32(tap) + 0.5) / f32(taps) - 0.5) * wide - 0.5;
        let whole = floor(at);
        let left = textureLoad(columns, vec2i(clamp(i32(whole), 0, limit), 0), 0);
        let right = textureLoad(columns, vec2i(clamp(i32(whole) + 1, 0, limit), 0), 0);
        let kept = mix(left, right, at - whole);
        sum += kept * kept * kept * kept;
    }
    return sum / f32(taps);
}

// The mean light of one whole column of the picture.
fn whole_column(column: i32) -> vec3f {
    let kept = textureLoad(columns, vec2i(column, 0), 0).rgb;
    let squared = kept * kept;
    return squared * squared;
}

// Light shown brighter before the picture settles, by `over` times itself, but by less than a
// tenth of full light, and not past a light just under white. So the settling is no flash
// whatever the picture is, and a tab with a light ground is not driven to white.
fn lifted(light: vec3f, over: f32) -> vec3f {
    let most = max(light.r, max(light.g, light.b));
    if most <= 0. {
        return light;
    }
    let more = min(most + min(most * over, 0.09), max(most, 0.95));
    return light * (more / most);
}

fn most_of(light: vec3f) -> f32 {
    return max(light.r, max(light.g, light.b));
}

// How bright the mean light `most` of `rows` rows of the picture is shown, pressed into one
// pixel. One row is shown as it is. The more rows, the more the scale is bent (toward the root,
// then the root's root): the light is kept, so the lower the lit area the brighter, and a
// sparse place stays clearly darker than a dense one.
fn kept(most: f32, rows: f32) -> f32 {
    let root = sqrt(most);
    let slightly = mix(most, root, clamp(2. - 2. * tube.bend, 0., 1.));
    let strongly = mix(root, sqrt(root), clamp(2. - 4. * tube.bend, 0., 1.));
    return min(mix(0.9, 1., 1. / rows) * select(strongly, slightly, tube.bend >= 0.5), 1.);
}

// A bump: 1 at 0, falling off evenly to both sides, a quarter at 1.
fn bump(away: f32) -> f32 {
    let fall = 1. / (1. + away * away);
    return fall * fall;
}

// One wave from -1 to 1 for each 1 of `turns`, made of parabolas: no sine of the card's own.
fn wave(turns: f32) -> f32 {
    let u = 2. * fract(turns) - 1.;
    return 4. * u * (1. - abs(u));
}

// How far the row at `down` (0 the panel's top, 1 its bottom) is shifted sideways, in pixels:
// the wave of the hunting oscillator, which runs through the rows, and the hum's one bend.
fn row_shift(down: f32) -> f32 {
    return tube.hunt.x * wave(tube.hunt_rows * down) + tube.hunt.y * wave(tube.hunt_rows * down + 0.25)
        + tube.hum.x * wave(down) + tube.hum.y * wave(down + 0.25);
}

// The area under the scan lines' darkness from 0 to `lines`: each line is bright in its middle
// and dark at its edges, a parabola between.
fn dark_area(lines: f32) -> vec2f {
    let whole = floor(lines);
    let part = lines - whole;
    return vec2f(whole, part - part * part * (2. - 4. / 3. * part));
}

// The colour `mean` shown as bright as `shown`: its own colour, hot places toward white the
// more the picture is pressed.
fn coloured(mean: vec3f, shown: f32, rows: f32) -> vec3f {
    let most = most_of(mean);
    if most <= 0. {
        return vec3f(0.);
    }
    return mix(mean * (shown / most), vec3f(shown), smoothstep(0.5, 1., shown) * (1. - 1. / rows));
}

@vertex fn vs(@builtin(vertex_index) index: u32) -> Vertex {
    let uv = vec2f(f32(index & 1u), f32(index >> 1u));
    let local = vec4f(uv * vec2f(2, -2) + vec2f(-1, 1), 0, 1);
    // The densest place of the picture as the lit area shows it, found once here and not for
    // every pixel: of all stretches of as many columns as one pixel stands for, the one with
    // the most light (for a number of columns between two whole ones, between the two).
    let count = i32(textureDimensions(columns).x);
    let pressed = max(0.5 / tube.half.x * f32(count) / tube.size.x, 1. + 2. * tube.glow);
    let few = clamp(i32(floor(pressed)), 1, count);
    let more = min(few + 1, count);
    var narrow = vec3f(0.);
    var wide = vec3f(0.);
    var densest = vec2f(0.);
    var all = vec3f(0.);
    for (var column = 0; column < count; column++) {
        let here = whole_column(column);
        all += here;
        narrow += here;
        wide += here;
        if column >= few {
            narrow -= whole_column(column - few);
        }
        if column >= more {
            wide -= whole_column(column - more);
        }
        densest = max(densest, vec2f(most_of(narrow) / f32(few), most_of(wide) / f32(more)));
    }
    let between = mix(densest.x, densest.y, clamp(pressed - f32(few), 0., 1.));
    // The high voltage sags under the light the picture has to give: its mean light, found here
    // from the same columns.
    let swell = tube.swell.x + tube.swell.y * min(most_of(all) / f32(count), 1.);
    return Vertex(panel.projection * (panel.model * local), uv, between, swell);
}

@fragment fn fs(v: Vertex) -> @location(0) vec4f {
    // Where the circuits have the beam: off the middle, and this row shifted sideways. What
    // is lit is found from there, so a row that is shifted leaves the panel bare where it came
    // from, and nothing of the picture is read from past its edge.
    let from_middle = (v.uv - vec2f(0.5)) * tube.size - tube.off - vec2f(row_shift(v.uv.y), 0.);
    let half = tube.half * (1. + v.swell);
    let lit = half * tube.size;
    // how far outside the lit area this pixel is
    let outside = length(max(abs(from_middle) - lit, vec2f(0.)));
    let reach = max(4. * tube.halo * step(0.001, tube.glow), 1.);
    var colour = vec3f(0.);
    var cover = 0.;
    if tube.fade > 0. && outside < reach {
        // The whole picture is pressed into the lit area: this pixel (outside it, the nearest
        // one in it) stands for a piece of the picture, some columns wide and some rows high.
        let texels = vec2f(textureDimensions(console));
        let limit = vec2i(texels) - vec2i(1);
        let stretch = vec2f(0.5) / half;
        let piece = max(stretch * texels / tube.size, vec2f(1.));
        let near = clamp(from_middle, -lit, lit);
        let centre = (vec2f(0.5) + near / tube.size * stretch) * texels;

        // The picture is a little too bright before it settles, most under the band that runs
        // over it: the more so the less it is pressed, the pressed light has its own scale.
        let band = tube.band_gain * bump((centre.y / texels.y - tube.band) / 0.06);
        let over = ((tube.gain + band) * (tube.gain + band) - 1.) / piece.y;

        // The light of the picture's whole columns here: all there is while the lit area is
        // low, and its glow in the picture's own colours. Up to 3 % of the height it is
        // measured against the picture's own densest place, which comes near white (against
        // no less than 3 % of full light, so a nearly empty tab stays dim); from there it
        // falls evenly to the light kept, which it is at a third of the height.
        let column = column_light(centre.x, max(piece.x, 1. + 2. * tube.glow));
        let most = most_of(column.rgb);
        let against = 0.9 * sqrt(min(most / max(v.densest, 0.03), 1.));
        let line = mix(against, kept(most_of(lifted(column.rgb, over)), piece.y), tube.low);
        var light = coloured(column.rgb, line, piece.y);
        var ink = min(column.a * piece.y, 1.);
        if tube.picture > 0. && outside < 1. {
            // Pressed, the letters are not the still picture's pixels added up but drawn for
            // the size they are seen at, from their shapes: that picture takes over evenly as
            // the pressing begins (all of it where a pixel stands for half as much again), so
            // nothing jumps where the still picture ends.
            let shut = 0.25 / (tube.half.x * tube.half.y) - 1.;
            let shapes = tube.shapes * clamp(2. * shut, 0., 1.);
            var sum = vec4f(0.);
            if shapes < 1. {
                // The still picture: the light of the rows that fall on this pixel, added up;
                // across its columns the mean, each by its share too. A piece of one row or
                // one column is that pixel of the picture, whole: the clear picture comes out
                // pixel for pixel, and the pressing leaves it evenly.
                let one = piece < vec2f(1.0001);
                let first = select(centre - 0.5 * piece, floor(centre), one);
                let last = first + select(piece, vec2f(1.), one);
                let begin = max(vec2i(floor(first)), vec2i(0));
                let end = min(vec2i(ceil(last)), limit + vec2i(1));
                for (var row = begin.y; row < end.y; row++) {
                    let high = max(min(f32(row) + 1., last.y) - max(f32(row), first.y), 0.);
                    for (var column = begin.x; column < end.x; column++) {
                        let wide = max(min(f32(column) + 1., last.x) - max(f32(column), first.x), 0.);
                        let here = textureLoad(console, vec2i(column, row), 0);
                        sum += vec4f(to_light(here.rgb), here.a) * (high * wide);
                    }
                }
                sum /= last.x - first.x;
            }
            if shapes > 0. {
                // It lies where a steady beam lights it, pixel on pixel; with the beam off its
                // place, between four of its pixels, reckoned by hand in steps of a 64th.
                let fine = vec2f(textureDimensions(pressed));
                let most = vec2i(fine) - vec2i(1);
                let exact = (vec2f(0.5) + near / (1. + v.swell) / tube.size) * fine - vec2f(0.5);
                let spot = floor(exact * 64. + vec2f(0.5)) / 64.;
                let whole = floor(spot);
                let part = spot - whole;
                let a = clamp(vec2i(whole), vec2i(0), most);
                let b = clamp(vec2i(whole) + vec2i(1), vec2i(0), most);
                let drawn = mix(
                    mix(textureLoad(pressed, a, 0), textureLoad(pressed, vec2i(b.x, a.y), 0), part.x),
                    mix(textureLoad(pressed, vec2i(a.x, b.y), 0), textureLoad(pressed, b, 0), part.x),
                    part.y,
                );
                let shown = vec4f(pressed_light(drawn.rgb, clamp(shut / 3., 0., 1.)), drawn.a);
                sum = mix(sum, shown * piece.y, shapes);
            }
            let mean = lifted(sum.rgb / piece.y, over);
            let picture = coloured(mean, kept(most_of(mean), piece.y), piece.y);
            light = mix(light, picture, tube.picture);
            ink = mix(ink, min(sum.a, 1.), tube.picture);
        }
        // with the high voltage under its mark the beam is weaker: darker as it is too large
        light = max(light, vec3f(tube.ground * tube.ground)) * (1. - tube.darker * v.swell);

        // one pixel of soft edge, and around it the glow of what is lit there
        let inside = clamp(1. - outside, 0., 1.);
        let far = max(1. - outside / reach, 0.);
        let fall = max(inside, tube.glow * far * far * bump(sqrt(outside / tube.halo)));
        // The scan lines are the picture's own rows, pressed with it: no pattern of theirs
        // runs against the text's. Where several fall on one pixel it takes their mean. The
        // line itself has none (all the light is in it); they come with the picture.
        let line_top = (centre.y - 0.5 * piece.y - 0.5 * texels.y) / tube.pitch + 0.5;
        let dark = dark_area(line_top + piece.y / tube.pitch) - dark_area(line_top);
        let lines = 1. - tube.scan * tube.low * (dark.x / 3. + dark.y) * tube.pitch / piece.y;
        colour = from_light(light) * (lines * fall * tube.fade);
        cover = (1. - (1. - ink * fall) * (1. - tube.dim * inside)) * tube.fade;
    }

    // the electron beam: a white core, a softer ring
    let off = length(from_middle);
    let ring = max(1. - off / (8. * tube.beam_ring), 0.);
    let glare = bump(off / tube.beam_core) + 0.3 * ring * ring * bump(sqrt(off / tube.beam_ring));
    let spot = min(tube.beam * glare, 1.);
    let beam = mix(spot, spot * spot, tube.linear);
    colour += vec3f(beam);
    cover = 1. - (1. - cover) * (1. - beam);
    return vec4f(min(colour, vec3f(1.)), cover);
}
