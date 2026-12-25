use super::*;
use zeno::{Command, PathData};

pub(super) fn number(v: &str) -> Result<f32> {
    v.trim()
        .parse::<f32>()
        .ok()
        .filter(|n| n.is_finite())
        .ok_or_else(|| unsupported("number"))
}
pub(super) fn length(v: &str, basis: f32) -> Result<f32> {
    let v = v.trim();
    for (unit, factor) in [
        ("%", basis / 100.),
        ("px", 1.),
        ("in", 96.),
        ("cm", 96. / 2.54),
        ("mm", 96. / 25.4),
        ("pt", 96. / 72.),
        ("pc", 16.),
    ] {
        if let Some(n) = v.strip_suffix(unit) {
            return Ok(number(n)? * factor);
        }
    }
    number(v).map_err(|_| unsupported("length"))
}
pub(super) fn unit(v: &str) -> Result<f32> {
    Ok(length(v, 1.)?.clamp(0., 1.))
}
pub(super) fn coord(e: &Element, key: &str, basis: f32) -> Result<f32> {
    length(property(e, key).unwrap_or("0"), basis)
}
fn numbers(v: &str) -> Result<Vec<f32>> {
    v.split(|c: char| c.is_ascii_whitespace() || c == ',')
        .filter(|s| !s.is_empty())
        .map(number)
        .collect()
}
pub(super) fn view_box(e: &Element) -> Result<Option<[f32; 4]>> {
    e.attr("viewBox")
        .map(|v| numbers(v)?.try_into().map_err(|_| unsupported("viewBox")))
        .transpose()
}

impl Context<'_> {
    pub(super) fn viewport(&mut self, view: &Element, root: Option<NaturalSize>) -> Result<bool> {
        let Some([x, y, w, h]) = view_box(view)? else {
            // Gecko-style SVG image synthesis: map definite root dimensions
            // to the entire concrete viewport (implicit preserveAspectRatio=none).
            if let Some(root) = root {
                let w = root.width.filter(|w| *w > 0.).unwrap_or(self.size[0]);
                let h = root.height.filter(|h| *h > 0.).unwrap_or(self.size[1]);
                self.ts = self.ts.pre_scale(self.size[0] / w, self.size[1] / h);
                self.size = [w, h];
            }
            return Ok(true);
        };
        if w <= 0. || h <= 0. {
            return Ok(false);
        }
        let [vw, vh] = self.size;
        let (mut sx, mut sy) = (vw / w, vh / h);
        let mut parts = view
            .attr("preserveAspectRatio")
            .unwrap_or("xMidYMid")
            .split_whitespace();
        let align = parts.next().unwrap_or_default();
        let (mut dx, mut dy) = (0., 0.);
        // The root's raster is its concrete size rounded to whole pixels: a gap or
        // overhang under one pixel is that rounding, not letterboxing, so the
        // viewBox stretches over it instead of leaving partly covered edge pixels.
        let rounding = root.is_some() && (vw - w * sx.min(sy)).abs() < 1. && (vh - h * sx.min(sy)).abs() < 1.;
        if align != "none" && !rounding {
            let s = match parts.next() {
                None | Some("meet") => sx.min(sy),
                Some("slice") => sx.max(sy),
                _ => return Err(unsupported("preserveAspectRatio")),
            };
            let offset = |a, extra: f32| match a {
                "Min" => Ok(0.),
                "Mid" => Ok(extra * 0.5),
                "Max" => Ok(extra),
                _ => Err(unsupported("preserveAspectRatio")),
            };
            let (ax, ay) = align
                .strip_prefix('x')
                .and_then(|s| s.split_once('Y'))
                .ok_or_else(|| unsupported("preserveAspectRatio"))?;
            dx = offset(ax, vw - w * s)?;
            dy = offset(ay, vh - h * s)?;
            sx = s;
            sy = s;
        }
        self.ts = self.ts.pre_translate(dx, dy).pre_scale(sx, sy).pre_translate(-x, -y);
        self.size = [w, h];
        Ok(true)
    }
}

pub(super) fn transform(mut s: &str) -> Result<Transform> {
    let mut ts = Transform::identity();
    while !s.trim().is_empty() {
        let (name, rest) = s.split_once('(').ok_or_else(|| unsupported("transform"))?;
        let (args, rest) = rest.split_once(')').ok_or_else(|| unsupported("transform"))?;
        let a = numbers(args)?;
        let t = match (name.trim(), a.as_slice()) {
            ("translate", [x]) => Transform::from_translate(*x, 0.),
            ("translate", [x, y]) => Transform::from_translate(*x, *y),
            ("scale", [x]) => Transform::from_scale(*x, *x),
            ("scale", [x, y]) => Transform::from_scale(*x, *y),
            ("matrix", [a, b, c, d, e, f]) => Transform::from_row(*a, *b, *c, *d, *e, *f),
            ("rotate", [a]) => Transform::from_rotate(*a),
            ("rotate", [a, x, y]) => Transform::from_rotate_at(*a, *x, *y),
            ("skewX", [a]) => Transform::from_skew(a.to_radians().tan(), 0.),
            ("skewY", [a]) => Transform::from_skew(0., a.to_radians().tan()),
            _ => return Err(unsupported("transform")),
        };
        ts = ts.pre_concat(t);
        s = rest.trim_start().trim_start_matches(',');
    }
    if !ts.is_finite() {
        return Err(unsupported("transform"));
    }
    Ok(ts)
}

pub(super) fn diagonal([w, h]: [f32; 2]) -> f32 {
    w.hypot(h) * std::f32::consts::FRAC_1_SQRT_2
}
const PATH_BYTES: usize = 128 * 1024;
const PATH_COMMANDS: usize = 16384;

pub(super) fn shape(e: &Element, size: [f32; 2]) -> Result<Option<Path>> {
    let [w, h] = size;
    let x = |key| coord(e, key, w);
    let y = |key| coord(e, key, h);
    let mut p = PathBuilder::new();
    match e.name.local.as_str() {
        "rect" => {
            let (a, b, width, height) = (x("x")?, y("y")?, x("width")?, y("height")?);
            if width <= 0. || height <= 0. {
                return Ok(None);
            }
            let rx = property(e, "rx").map(|v| length(v, w)).transpose()?;
            let ry = property(e, "ry").map(|v| length(v, h)).transpose()?;
            let (u, v) = (
                rx.or(ry).unwrap_or(0.).min(width / 2.),
                ry.or(rx).unwrap_or(0.).min(height / 2.),
            );
            if u <= 0. || v <= 0. {
                p.push_rect(Rect::from_xywh(a, b, width, height).ok_or_else(|| unsupported("rect"))?);
            } else {
                let (r, d) = (a + width, b + height);
                let (i, j) = (u * 0.44771525, v * 0.44771525);
                p.move_to(a + u, b);
                p.line_to(r - u, b);
                p.cubic_to(r - i, b, r, b + j, r, b + v);
                p.line_to(r, d - v);
                p.cubic_to(r, d - j, r - i, d, r - u, d);
                p.line_to(a + u, d);
                p.cubic_to(a + i, d, a, d - j, a, d - v);
                p.line_to(a, b + v);
                p.cubic_to(a, b + j, a + i, b, a + u, b);
                p.close();
            }
        }
        "circle" => p.push_circle(x("cx")?, y("cy")?, coord(e, "r", diagonal(size))?),
        "ellipse" => {
            let radius = |key, basis| {
                property(e, key)
                    .filter(|s| *s != "auto")
                    .map(|s| length(s, basis))
                    .transpose()
            };
            let (rx, ry) = (radius("rx", w)?, radius("ry", h)?);
            let (u, v) = (rx.or(ry).unwrap_or(0.), ry.or(rx).unwrap_or(0.));
            if u <= 0. || v <= 0. {
                return Ok(None);
            }
            if let Some(rect) = Rect::from_xywh(x("cx")? - u, y("cy")? - v, 2. * u, 2. * v) {
                p.push_oval(rect)
            }
        }
        "line" => {
            p.move_to(x("x1")?, y("y1")?);
            p.line_to(x("x2")?, y("y2")?)
        }
        "polygon" | "polyline" => {
            let points = e.attr("points").unwrap_or("");
            if points.len() > PATH_BYTES {
                return Err(unsupported("path-limit"));
            }
            let tokens = points
                .split(|c: char| c.is_ascii_whitespace() || c == ',')
                .filter(|v| !v.is_empty());
            if tokens.clone().take(PATH_COMMANDS * 2 + 1).count() > PATH_COMMANDS * 2 {
                return Err(unsupported("path-limit"));
            }
            let mut values = tokens.map(number);
            while let Some(x) = values.next() {
                let x = x?;
                let Some(y) = values.next() else { break };
                if p.is_empty() {
                    p.move_to(x, y?);
                } else {
                    p.line_to(x, y?);
                }
            }
            if e.name.local == "polygon" {
                p.close()
            }
        }
        "path" => {
            let d = e.attr("d").unwrap_or("").trim();
            if d.is_empty() {
                return Ok(None);
            }
            if d.len() > PATH_BYTES {
                return Err(unsupported("path-limit"));
            }
            // zeno reads an arc's implicit repeats as a syntax error: name each arc
            let explicit = explicit_arcs(d);
            let d = explicit.as_deref().unwrap_or(d);
            zeno::validate_svg(d).map_err(|_| unsupported("path"))?;
            for (i, cmd) in d.commands().enumerate() {
                if i >= PATH_COMMANDS {
                    return Err(unsupported("path-limit"));
                }
                match cmd {
                    Command::MoveTo(a) => p.move_to(a.x, a.y),
                    Command::LineTo(a) => p.line_to(a.x, a.y),
                    Command::CurveTo(a, b, c) => p.cubic_to(a.x, a.y, b.x, b.y, c.x, c.y),
                    Command::QuadTo(a, b) => p.quad_to(a.x, a.y, b.x, b.y),
                    Command::Close => p.close(),
                }
            }
        }
        tag => return Err(unsupported(tag)),
    }
    Ok(p.finish())
}

/// `d` with each arc's implicit repeat given its command letter (`a1 1 0 0 1 2 2 1 1 0 0 1 3 3`
/// becomes `a1 1 0 0 1 2 2a1 1 0 0 1 3 3`), or `None` when it has no arc. Flags may be written
/// without separators (`a1 1 0 011 1`). Anything it cannot read is left for the validator.
pub(super) fn explicit_arcs(d: &str) -> Option<String> {
    if !d.bytes().any(|b| b == b'a' || b == b'A') {
        return None;
    }
    let b = d.as_bytes();
    let mut out = String::with_capacity(d.len() + 16);
    let (mut i, mut cmd, mut args) = (0, 0u8, 0usize);
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_alphabetic() && c != b'e' && c != b'E' {
            cmd = c;
            args = 0;
            out.push(c as char);
            i += 1;
            continue;
        }
        if c.is_ascii_whitespace() || c == b',' {
            out.push(c as char);
            i += 1;
            continue;
        }
        let arc = cmd == b'a' || cmd == b'A';
        if arc && args > 0 && args % 7 == 0 {
            out.push(cmd as char);
        }
        let start = i;
        if arc && matches!(args % 7, 3 | 4) && (c == b'0' || c == b'1') {
            i += 1;
        } else {
            if c == b'+' || c == b'-' {
                i += 1;
            }
            let digits = |i: &mut usize| {
                while *i < b.len() && b[*i].is_ascii_digit() {
                    *i += 1;
                }
            };
            digits(&mut i);
            if i < b.len() && b[i] == b'.' {
                i += 1;
                digits(&mut i);
            }
            if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
                i += 1;
                if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
                    i += 1;
                }
                digits(&mut i);
            }
            if i == start {
                // not a number: leave the rest as it is
                out.push_str(&d[i..]);
                return Some(out);
            }
        }
        out.push_str(&d[start..i]);
        if arc {
            // keep the next number apart from this one
            out.push(' ');
        }
        args += 1;
    }
    Some(out)
}
