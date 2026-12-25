// The ball (ball_scheme.rs): a padded leather ball, its surface displaced (shape.rs: the same function on
// the CPU). Each panel is pillowed, its crown on the outer sphere and its sides falling towards its
// seams; along every seam the surface dips into a narrow groove where the stitches are. So its
// outline is gently scalloped where seams cross it, and the light follows the shape.
//
// Lit by one point light moving inside the cube (light.rs), and traced per pixel: each
// pixel's ray (parallel to the one from the camera to the ball's centre, at the size perspective
// gives the ball there, so it is round wherever it is) is marched through the thin shell between
// the outer sphere and the grooves' floor against the surface's radius in the ray's direction,
// the crossing halved down; from the hit a shadow ray goes to the light (soft: the light is a
// small bulb, so the pillows shade the seams under a grazing light and the terminator is soft),
// the horizons across the seams give their occlusion, and the clear coat reflects one ray against
// a faint environment (the bulb, its glow, the room's gradient). trace.rs is the CPU's twin.
//
// All of a pixel's rays are one loop with phases, the surface's radius computed once a turn at
// the point the phase asks for: one copy of `skin` in the compiled code (FXC, under WebGL2 on
// Windows, inlines every call), and a pixel that has finished marching goes on to its shadow
// while its neighbour at the outline still marches. Bounded loops (the bound from the uniform),
// uniform arrays, no derivatives, no texture: WebGL2's GLSL ES 3.0 runs it. No randomness: the
// same uniform gives the same picture.

const PI: f32 = 3.14159265;
const PANELS: i32 = 32;
const PENTAGONS: i32 = 12;
// the hard cap on the loop's turns (the CPU sends at most 48 + 6 + 1 + 24 + 4 = 83)
const TURNS: i32 = 96;
// the phases of a pixel's loop
const MARCH: i32 = 0;
const HALVE: i32 = 1;
const AT: i32 = 2;
const SHADOW: i32 = 3;
const HORIZON: i32 = 4;
const DONE: i32 = 5;
// a shadow ray starts this far above the surface (outer radii), and half a pixel more
const LIFT: f32 = 0.0002;
// over how many pixels of a shadow ray the pixel's floor on the penumbra grows in
const SHADOW_RAMP: f32 = 8.0;
// the horizon's samples across the seams, radians from the hit: cos and sin of the inner pair's
// angle (0.035) and the outer pair's (0.09)
const IN_COS: f32 = 0.99938756;
const IN_SIN: f32 = 0.03499285;
const OUT_COS: f32 = 0.99595273;
const OUT_SIN: f32 = 0.08987855;
// the clear coat's roughness (radians): how much the bulb's reflection spreads with distance
const COAT_ROUGH: f32 = 0.05;
// the bulb's and the glow's strength in the coat (before Fresnel)
const BULB_STRENGTH: f32 = 30.0;
const GLOW_STRENGTH: f32 = 18.0;

struct Ball {
    // the camera's place (xyz) and tan(half the vertical field of view) (w)
    eye: vec4<f32>,
    // x: the surface's width over its height, y: a pixel's height in NDC (2 / height),
    // z: 1 when the target is sRGB (colours given in linear light), else 0, w: brightness
    view: vec4<f32>,
    // the centre (xyz) and the outer radius (w), in window heights
    centre: vec4<f32>,
    // the quad that covers the ball on the screen, in NDC: x0, y0, x1, y1
    quad: vec4<f32>,
    // the ball's own axes in the world's (it turns with its spin)
    axis_x: vec4<f32>,
    axis_y: vec4<f32>,
    axis_z: vec4<f32>,
    // x: half a seam's length (the sine of its angle), y: the groove's half width (radians),
    // z: stitches along a seam, w: how far the seams' soft minimum reaches (radians)
    seam: vec4<f32>,
    // in parts of the outer radius: x the pillow's rise, y how far in it rises (radians),
    // z the groove's depth, w the lowest the surface goes (a groove's floor)
    shape: vec4<f32>,
    // the light's place (xyz, window heights, the world's frame) and strength (w)
    light: vec4<f32>,
    // x the bulb's radius, y the glow's radius, z the fall-off's distance (window heights),
    // w the room's level
    lamp: vec4<f32>,
    // x march turns, y halvings, z shadow steps, w horizon samples (0, 2 or 4)
    quality: vec4<f32>,
    // x the traced shadow's weight, y the traced occlusion's, z the outer horizon pair's,
    // w how strongly the occlusion darkens (K)
    blend: vec4<f32>,
    // the panels in the ball's frame: the unit normal over the plane's distance (xyz), the
    // plane's distance (w); the pentagons first
    panels: array<vec4<f32>, 32>,
};

@group(0) @binding(0) var<uniform> ball: Ball;

struct Out {
    @builtin(position) position: vec4<f32>,
    @location(0) ndc: vec2<f32>,
};

@vertex
fn vs(@builtin(vertex_index) index: u32) -> Out {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(1.0, 1.0),
    );
    let p = mix(ball.quad.xy, ball.quad.zw, corners[index]);
    var out: Out;
    out.position = vec4<f32>(p, 0.0, 1.0);
    out.ndc = p;
    return out;
}

// what the surface is made of in a direction (shape.rs's `skin`)
struct Skin {
    own: i32,
    next: i32,
    // the nearest seam: its distance (the sine of the angle) and its plane's unit normal, into
    // this panel
    d1: f32,
    m1: vec3<f32>,
    // the soft minimum of the three nearest seams' distances, and the way it grows
    ds: f32,
    pull: vec3<f32>,
    // the surface's radius there, in parts of the outer radius
    r: f32,
};

fn pillow(ds: f32) -> f32 {
    let y = 1.0 - clamp(ds / ball.shape.y, 0.0, 1.0);
    return ball.shape.x * (1.0 - y * y * y);
}

// how fast the pillow rises with ds
fn pillow_slope(ds: f32) -> f32 {
    let x = ds / ball.shape.y;
    let y = 1.0 - clamp(x, 0.0, 1.0);
    let inside = step(0.0, x) * step(x, 1.0);
    return 3.0 * ball.shape.x / ball.shape.y * y * y * inside;
}

fn groove(d: f32) -> f32 {
    let x = clamp(d / ball.seam.y, 0.0, 1.0);
    return ball.shape.z * (1.0 - x * x * (3.0 - 2.0 * x));
}

// how fast the surface climbs out of the groove with d
fn groove_slope(d: f32) -> f32 {
    let x = clamp(d / ball.seam.y, 0.0, 1.0);
    return ball.shape.z * 6.0 * x * (1.0 - x) / ball.seam.y;
}

// called at one place only (the loop in fs): it is the bulk of the shader's work
fn skin(u: vec3<f32>) -> Skin {
    // the four panels whose planes the ray meets first, in that order
    var s = vec4<f32>(-1.0e9);
    var id = vec4<i32>(0);
    for (var i = 0; i < PANELS; i++) {
        let v = dot(u, ball.panels[i].xyz);
        if v > s.w {
            if v > s.z {
                s.w = s.z;
                id.w = id.z;
                if v > s.y {
                    s.z = s.y;
                    id.z = id.y;
                    if v > s.x {
                        s.y = s.x;
                        id.y = id.x;
                        s.x = v;
                        id.x = i;
                    } else {
                        s.y = v;
                        id.y = i;
                    }
                } else {
                    s.z = v;
                    id.z = i;
                }
            } else {
                s.w = v;
                id.w = i;
            }
        }
    }
    var out: Skin;
    out.own = id.x;
    let w0 = ball.panels[id.x].xyz;
    out.d1 = 1.0e9;
    out.next = id.y;
    out.m1 = vec3<f32>(0.0);
    var sum = 0.0;
    var pull = vec3<f32>(0.0);
    // the three neighbours, without a local array (an indexed one is slow on D3D11)
    for (var k = 0; k < 3; k++) {
        let j = select(select(id.w, id.z, k == 1), id.y, k == 0);
        let diff = w0 - ball.panels[j].xyz;
        let m = diff / length(diff);
        let d = dot(u, m);
        if d < out.d1 {
            out.d1 = d;
            out.next = j;
            out.m1 = m;
        }
        let e = exp(-d / ball.seam.w);
        sum = sum + e;
        pull = pull + e * m;
    }
    out.ds = -ball.seam.w * log(max(sum, 1.0e-30));
    out.pull = pull / max(sum, 1.0e-30);
    out.r = 1.0 - ball.shape.x + pillow(out.ds) - groove(out.d1);
    return out;
}

// the surface's slope (the radius's gradient across the sphere) at the unit direction u
fn slope(sk: Skin, u: vec3<f32>) -> vec3<f32> {
    let pull_t = sk.pull - u * dot(u, sk.pull);
    let m1_t = sk.m1 - u * dot(u, sk.m1);
    return pull_t * pillow_slope(sk.ds) + m1_t * groove_slope(sk.d1);
}

// the cosine of how high the pillows' surface at `q` (outer radii) stands above the plane through
// `base` at right angles to `up`, seen from `base` (1: not above it)
fn horizon_cos(q: vec3<f32>, base: vec3<f32>, up: vec3<f32>) -> f32 {
    let w = q - base;
    let h = dot(w, up);
    let across = length(w - up * h);
    return select(1.0, across / max(sqrt(across * across + h * h), 1.0e-9), h > 0.0);
}

// linear light as the target takes it: as it is for an sRGB target, else sRGB-encoded
fn encode(c: vec3<f32>) -> vec3<f32> {
    if ball.view.z > 0.5 {
        return c;
    }
    let low = c * 12.92;
    let high = 1.055 * pow(max(c, vec3<f32>(0.0)), vec3<f32>(1.0 / 2.4)) - 0.055;
    return select(high, low, c <= vec3<f32>(0.0031308));
}

// Blinn-Phong, normalised: a light from `l` on a surface of normal n seen from v
fn glint(n: vec3<f32>, v: vec3<f32>, l: vec3<f32>, shine: f32) -> f32 {
    let h = normalize(l + v);
    return (shine + 8.0) / (8.0 * PI) * pow(max(dot(n, h), 0.0), shine) * max(dot(n, l), 0.0);
}

// a soft shoulder above 0.8 in linear light (unchanged below): a close light rolls off
fn shoulder(c: vec3<f32>) -> vec3<f32> {
    let over = max(c - vec3<f32>(0.8), vec3<f32>(0.0));
    return min(c, vec3<f32>(0.8)) + 0.2 * (vec3<f32>(1.0) - exp(-over / 0.2));
}

@fragment
fn fs(input: Out) -> @location(0) vec4<f32> {
    let tan_half = ball.eye.w;
    let centre = ball.centre.xyz;
    let radius = ball.centre.w;
    let towards = centre - ball.eye.xyz;
    // the centre's depth in front of the camera, and its place on the screen (as tangents)
    let depth = towards.z;
    let at = towards.xy / depth;
    // this pixel's place from it, in outer radii (perspective's size at that depth)
    let here = vec2<f32>(input.ndc.x * tan_half * ball.view.x, input.ndc.y * tan_half);
    let q = (here - at) * depth / radius;
    let pixel = ball.view.y * tan_half * depth / radius;
    let b = length(q);
    if b > 1.0 + pixel {
        discard;
    }
    let view = normalize(towards);
    let across_x = normalize(cross(vec3<f32>(0.0, 1.0, 0.0), view));
    let across_y = cross(view, across_x);
    let turn = mat3x3<f32>(ball.axis_x.xyz, ball.axis_y.xyz, ball.axis_z.xyz);
    let to_ball = transpose(turn);
    // the ray in the ball's frame: its direction, and its point nearest the centre
    let dir = to_ball * view;
    let c = to_ball * (q.x * across_x + q.y * across_y);
    let inner = ball.shape.w;
    // the light in the ball's frame, in outer radii
    let light_b = to_ball * (ball.light.xyz - centre) / radius;

    // what this frame's quality asks for
    let march_n = i32(ball.quality.x);
    let halvings = i32(ball.quality.y);
    let shadow_n = i32(ball.quality.z);
    let horizon_n = i32(ball.quality.w);
    let total = min(march_n + halvings + 1 + shadow_n + horizon_n + 1, TURNS);

    // the march's state
    var phase = AT;
    var hit = false;
    var t = 0.0;
    var t_end = 0.0;
    var least = 0.0;
    var before = 0.0;
    var f_before = 0.0;
    var nearest = 1.0e9;
    var march_left = march_n;
    if b < 1.0 {
        phase = MARCH;
        t = -sqrt(1.0 - b * b);
        t_end = select(sqrt(1.0 - b * b), -sqrt(max(inner * inner - b * b, 0.0)), b < inner);
        least = (t_end - t) / f32(max(march_n - 8, 1));
        before = t;
    }
    // the halving's
    var lo = 0.0;
    var hi = 0.0;
    var f_lo = 0.0;
    var f_hi = 0.0;
    var halved = 0;
    // what the hit is
    var sk = Skin(0, 0, 1.0, vec3<f32>(0.0), 1.0, vec3<f32>(0.0), 1.0);
    var u = vec3<f32>(0.0, 0.0, 1.0);
    var p_hit = u;
    var n0 = u;
    var coverage = 1.0;
    // the shadow ray's
    var lit = 1.0;
    var s_from = u;
    var s_dir = u;
    var s_t = 0.0;
    var s_exit = 0.0;
    var s_step = 0.0;
    var s_last = 0.0;
    var s_left = 0;
    var theta = 0.0;
    var light_d = 1.0;
    // the horizon's
    var h_k = 0;
    var h_way = u;
    var cos_in_a = 1.0;
    var cos_in_b = 1.0;
    var cos_out_a = 1.0;
    var cos_out_b = 1.0;

    for (var i = 0; i < total; i++) {
        if phase == DONE {
            break;
        }
        // the point this turn looks at
        var p: vec3<f32>;
        if phase == MARCH {
            p = c + dir * t;
        } else if phase == HALVE {
            p = c + dir * (0.5 * (lo + hi));
        } else if phase == AT {
            if hit {
                p = normalize(c + dir * t);
            } else {
                // missed: the outline's last pixel, shaded as the surface at the ray's point
                // nearest the centre
                p = select(c / max(b, 1.0e-6), to_ball * across_x, b < 1.0e-6);
            }
        } else if phase == SHADOW {
            p = s_from + s_dir * s_t;
        } else {
            // the horizon's samples: inner pair, then outer pair, on either side
            let outer_pair = h_k >= 2;
            let cs = select(IN_COS, OUT_COS, outer_pair);
            let sn = select(IN_SIN, OUT_SIN, outer_pair) * select(1.0, -1.0, (h_k & 1) == 1);
            p = u * cs + h_way * sn;
        }
        let lp = max(length(p), 1.0e-6);
        let pu = p / lp;
        let s = skin(pu);
        let f = lp - s.r;

        if phase == MARCH {
            nearest = min(nearest, f);
            march_left -= 1;
            if f <= 0.0 {
                hit = true;
                lo = before;
                hi = t;
                f_lo = f_before;
                f_hi = f;
                halved = 0;
                phase = select(AT, HALVE, halvings > 0);
            } else if t >= t_end || march_left <= 0 {
                phase = AT;
            } else {
                before = t;
                f_before = f;
                t = min(t + max(f * 0.75, least), t_end);
            }
        } else if phase == HALVE {
            let mid = 0.5 * (lo + hi);
            if f <= 0.0 {
                hi = mid;
                f_hi = f;
            } else {
                lo = mid;
                f_lo = f;
            }
            halved += 1;
            if halved >= halvings {
                // where the line between the last points outside and inside crosses the surface
                let span = f_lo - f_hi;
                t = select(hi, lo + (hi - lo) * clamp(f_lo / max(span, 1.0e-9), 0.0, 1.0), span > 1.0e-9);
                phase = AT;
            }
        } else if phase == AT {
            sk = s;
            u = pu;
            if !hit {
                nearest = min(nearest, b - s.r);
                coverage = clamp(0.5 - nearest / pixel, 0.0, 1.0);
            }
            if coverage <= 0.0 {
                phase = DONE;
            } else {
                p_hit = u * s.r;
                n0 = normalize(u - slope(s, u) / s.r);
                let to_light = light_b - p_hit;
                let dl = max(length(to_light), 1.0e-6);
                s_dir = to_light / dl;
                light_d = dl * radius;
                theta = ball.lamp.x / light_d;
                lit = 0.0;
                phase = DONE;
                // the shadow ray, if the traced shadow is wanted and the light above the surface
                if ball.blend.x > 0.0 && shadow_n > 0 && dot(n0, s_dir) > 0.0 {
                    s_from = p_hit + n0 * (LIFT + 0.5 * pixel);
                    let bq = dot(s_from, s_dir);
                    let oo = dot(s_from, s_from);
                    let through = bq * bq - (oo - inner * inner);
                    let out_disc = bq * bq - (oo - 1.0);
                    s_exit = select(0.0, -bq + sqrt(max(out_disc, 0.0)), out_disc > 0.0);
                    if through > 0.0 && -bq - sqrt(through) > 0.0 {
                        // through the ball's body
                        lit = 0.0;
                    } else if s_exit <= 0.0 {
                        lit = 1.0;
                    } else {
                        lit = 1.0;
                        s_step = s_exit / f32(shadow_n);
                        s_t = s_step;
                        s_last = 0.0;
                        s_left = shadow_n;
                        phase = SHADOW;
                    }
                }
                if phase == DONE && ball.blend.y > 0.0 && horizon_n >= 2 {
                    phase = HORIZON;
                }
                // the way across the seams the horizon is sampled along: the soft distance's
                let pull_t = s.pull - u * dot(u, s.pull);
                let m1_t = s.m1 - u * dot(u, s.m1);
                h_way = select(normalize(m1_t), normalize(pull_t), length(pull_t) > 1.0e-6);
                h_k = 0;
            }
        } else if phase == SHADOW {
            s_left -= 1;
            if f <= 0.0 {
                lit = 0.0;
                s_left = 0;
            } else {
                let g = length(slope(s, pu)) / s.r;
                let fc = f / sqrt(1.0 + g * g);
                // the nearest the ray came between this point and the last
                var near = fc;
                var at_t = s_t;
                if s_last > fc {
                    let y = fc * fc / (2.0 * s_last);
                    near = sqrt(max(fc * fc - y * y, 0.0));
                    at_t = max(s_t - y, 0.0);
                }
                let width = max(at_t * theta, min(pixel, at_t / SHADOW_RAMP));
                lit = min(lit, clamp(near / max(width, 1.0e-9), 0.0, 1.0));
                s_last = fc;
                if s_t >= s_exit {
                    s_left = 0;
                }
                s_t = min(s_t + max(0.75 * f, s_step), s_exit);
            }
            if s_left <= 0 {
                lit = lit * lit * (3.0 - 2.0 * lit);
                phase = select(DONE, HORIZON, ball.blend.y > 0.0 && horizon_n >= 2);
            }
        } else {
            // the pillows' surface there (the groove left out) against the sphere's tangent
            // plane at the hit's pillow
            let base = u * (sk.r + groove(sk.d1));
            let cs = horizon_cos(pu * (s.r + groove(s.d1)), base, u);
            if h_k == 0 {
                cos_in_a = cs;
            } else if h_k == 1 {
                cos_in_b = cs;
            } else if h_k == 2 {
                cos_out_a = cs;
            } else {
                cos_out_b = cs;
            }
            h_k += 1;
            if h_k >= horizon_n {
                phase = DONE;
            }
        }
    }
    if coverage <= 0.0 {
        discard;
    }

    let groove_w = ball.seam.y;
    // a pixel's size on the skin, in radians of the ball
    let facing = abs(dot(u, dir));
    let aa = pixel / max(facing, 0.2);
    // the shape's slopes: the pillow's, and the groove's walls (seen small, less than a pixel wide,
    // they fold into the seam's shade)
    let small = smoothstep(0.6, 1.6, groove_w / aa);
    let pull_t = sk.pull - u * dot(u, sk.pull);
    let m1_t = sk.m1 - u * dot(u, sk.m1);
    var grad = pull_t * pillow_slope(sk.ds) + m1_t * (groove_slope(sk.d1) * small);

    // the stitches: along the nearest seam, in its groove, measured the same from either side
    let lo_i = min(sk.own, sk.next);
    let hi_i = max(sk.own, sk.next);
    let d_lo = ball.panels[lo_i].w;
    let d_hi = ball.panels[hi_i].w;
    let n_lo = ball.panels[lo_i].xyz * d_lo;
    let n_hi = ball.panels[hi_i].xyz * d_hi;
    let cs = dot(n_lo, n_hi);
    let a_lo = (d_lo - cs * d_hi) / (1.0 - cs * cs);
    let a_hi = (d_hi - cs * d_lo) / (1.0 - cs * cs);
    let mid = normalize(a_lo * n_lo + a_hi * n_hi);
    let m_c = normalize(ball.panels[lo_i].xyz - ball.panels[hi_i].xyz);
    let tangent = normalize(cross(m_c, mid));
    let across = dot(u, m_c);
    let half = ball.seam.x;
    let count = ball.seam.z;
    let period = 2.0 * half / count;
    let along = (dot(u, tangent) + half) / period;
    let k = floor(along);
    let fr = along - k - 0.5;
    let on_seam = step(0.0, k) * step(k, count - 1.0);
    let dash = 0.22;
    let aa_s = aa / period;
    let lengthwise = 1.0 - smoothstep(dash - aa_s, dash + aa_s, abs(fr));
    let reach = groove_w * 0.8;
    let crosswise = 1.0 - smoothstep(reach - aa, reach + aa, abs(across));
    let stitch_shown = smoothstep(2.5, 5.0, period / aa);
    let stitch = lengthwise * crosswise * on_seam * stitch_shown;
    // each stitch a little thread across the groove's floor
    grad = grad + tangent * (sin(fr / dash * PI) * 0.25 * stitch);
    let n_ball = normalize(u - grad / sk.r);
    let n = normalize(turn * n_ball);
    let v = -view;

    // the colours: black pentagons, white hexagons, mixed across the seam's middle
    let own_black = sk.own < PENTAGONS;
    let next_black = sk.next < PENTAGONS;
    let black = vec3<f32>(0.012, 0.012, 0.013);
    let white = vec3<f32>(0.84, 0.84, 0.825);
    let own_colour = select(white, black, own_black);
    let next_colour = select(white, black, next_black);
    let albedo = mix(next_colour, own_colour, clamp(0.5 + sk.d1 / (2.0 * max(aa, 1.0e-4)), 0.5, 1.0));

    // the occlusion: the plain shade from the depth below the crowns, or the traced horizons across
    // the seams (faded to the plain shade where the valley is under two pixels, and as the quality
    // asks); the groove's floor and the stitches darker still, as the seam's material
    let below = clamp((1.0 - sk.r) / (ball.shape.x + ball.shape.z), 0.0, 1.0);
    let shade_old = 1.0 - 0.45 * pow(below, 1.5);
    let side_a = min(cos_in_a, mix(1.0, cos_out_a, ball.blend.z));
    let side_b = min(cos_in_b, mix(1.0, cos_out_b, ball.blend.z));
    let seen = (1.0 + 0.5 * (side_a + side_b)) * 0.5;
    let shade_traced = clamp(1.0 - ball.blend.w * (1.0 - seen), 0.0, 1.0);
    let detail = smoothstep(1.0, 2.0, IN_SIN / aa);
    let shade = mix(shade_old, shade_traced, ball.blend.y * detail);
    let floor_ao = mix(0.4, 1.0, smoothstep(0.0, groove_w * 1.2 + aa, sk.d1));
    let ao = shade * floor_ao * (1.0 - 0.35 * stitch);

    // the light: where it is from the hit (the world's frame), how much arrives, how much of it
    // the ball itself hides (the traced shadow, or the terminator alone as it fades out)
    let hit_w = centre + turn * (p_hit * radius);
    let to_light = ball.light.xyz - hit_w;
    let l = normalize(to_light);
    let lc = normalize(ball.light.xyz - centre);
    let tint = vec3<f32>(1.0, 0.97, 0.92);
    let falls = light_d / ball.lamp.z;
    let arriving = ball.light.w / (1.0 + falls * falls);
    let n_l = dot(n, l);
    let terminator = smoothstep(-0.05, 0.25, n_l);
    let sh = mix(terminator, lit, ball.blend.x);
    let diffuse = tint * arriving * max(n_l, 0.0) * sh / PI;
    // the room the light lights, lighting the ball a little: brighter towards the light and above
    let fill = vec3<f32>(0.66, 0.72, 0.85);
    let room_light = fill * mix(0.02, 0.15, 0.5 + 0.5 * dot(n, lc)) * (0.85 + 0.3 * (0.5 + 0.5 * n.y))
        * ball.lamp.w;

    // the clear coat: one reflected ray against the faint environment (the bulb, its glow, the
    // room's dim gradient), more of it at a glancing angle
    let refl = reflect(-v, n);
    let n_v = max(dot(n, v), 0.0);
    let fresnel = 0.045 + 0.955 * pow(1.0 - n_v, 5.0);
    let t_star = max(dot(to_light, refl), 0.0);
    let miss = length(to_light - refl * t_star);
    let px_world = pixel * radius;
    let wb = max(max(ball.lamp.x, COAT_ROUGH * t_star), 2.0 * px_world);
    let spread = ball.lamp.x / wb;
    let bulb = BULB_STRENGTH * spread * spread * exp(-(miss / wb) * (miss / wb)) * sh;
    let glow = GLOW_STRENGTH * exp(-(miss / ball.lamp.y) * (miss / ball.lamp.y));
    let room = mix(vec3<f32>(0.015), vec3<f32>(0.3, 0.32, 0.35), smoothstep(-0.25, 0.9, refl.y))
        * (0.6 + 0.6 * max(dot(refl, lc), 0.0));
    let mirrored = (tint * (bulb + glow) + room) * fresnel;
    // and a broad sheen of the light, wider on the white leather than the black print
    let shine = select(60.0, 220.0, own_black);
    let sheen = tint * arriving * sh * glint(n, v, l, shine) * select(0.05, 0.08, own_black);
    let specular = mirrored * mix(0.25, 1.0, ao) + sheen * mix(0.25, 1.0, ao);
    var colour = albedo * (diffuse + room_light) * ao + specular;
    colour = shoulder(colour);

    // dimmer while the shell's text is over it: the brightness given, as the eye sees it
    let brightness = select(ball.view.w, pow(ball.view.w, 2.2), ball.view.z > 0.5);
    let shown = encode(clamp(colour, vec3<f32>(0.0), vec3<f32>(1.0))) * brightness;
    return vec4<f32>(shown * coverage, coverage);
}
