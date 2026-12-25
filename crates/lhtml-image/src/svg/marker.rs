//! SVG markers (SVG 2 §11.6): `marker-start`, `marker-mid`, `marker-end` and the
//! `marker` shorthand on `path`, `line`, `polyline` and `polygon`.
//!
//! The marker properties and the `marker` element's own geometry attributes are
//! consumed when the scene is parsed, like `clip-path`, so the paint validator
//! never sees them. Rendering places each marker at the shape's vertices.
use super::*;
use std::f32::consts::PI;

#[derive(Clone, Copy)]
enum Orient {
    Auto,
    AutoStartReverse,
    /// Degrees.
    Angle(f32),
}

struct Def {
    user_space: bool,
    width: Option<String>,
    height: Option<String>,
    ref_x: Option<String>,
    ref_y: Option<String>,
    orient: Orient,
    visible: bool,
}

/// One element's own marker declarations: `None` leaves a slot inherited,
/// `Some(None)` sets it to none.
type Decls = [Option<Option<NodeId>>; 3];

#[derive(Default)]
pub(super) struct Markers {
    decls: HashMap<NodeId, Decls>,
    defs: HashMap<NodeId, Def>,
}

impl Markers {
    /// Cascade an element's declarations into the inherited marker slots, so a
    /// `use` instance passes its markers to the shapes it draws.
    pub(super) fn cascade(&self, id: NodeId, refs: &mut [Option<NodeId>; 3]) {
        if let Some(decls) = self.decls.get(&id) {
            for (slot, decl) in refs.iter_mut().zip(decls) {
                if let Some(d) = decl {
                    *slot = *d;
                }
            }
        }
    }
}

/// Read a property (a style declaration wins over the attribute) and remove both.
fn take(e: &mut Element, key: &str) -> Option<String> {
    let value = property(e, key).map(str::to_owned);
    e.attrs.retain(|a| a.name.ns.is_some() || a.name.local != key);
    for attr in &mut e.attrs {
        if attr.name.ns.is_none() && attr.name.local == "style" {
            attr.value = attr
                .value
                .split(';')
                .filter(|d| {
                    !d.split_once(':')
                        .is_some_and(|(k, _)| k.trim().eq_ignore_ascii_case(key))
                })
                .collect::<Vec<_>>()
                .join(";");
        }
    }
    value
}

/// `none` clears, `inherit` keeps (no declaration), `url(#id)` names a marker.
fn reference(v: &str) -> Result<Option<Option<String>>> {
    match v.trim() {
        "none" => Ok(Some(None)),
        "inherit" => Ok(None),
        v => v
            .strip_prefix("url(#")
            .and_then(|s| s.strip_suffix(')'))
            .map(|s| Some(Some(s.trim().to_owned())))
            .ok_or_else(|| unsupported("marker")),
    }
}

fn orient(v: Option<&str>) -> Result<Orient> {
    let v = v.unwrap_or("0").trim();
    Ok(match v {
        "auto" => Orient::Auto,
        "auto-start-reverse" => Orient::AutoStartReverse,
        _ => {
            let (n, scale) = [("deg", 1.), ("grad", 0.9), ("rad", 180. / PI), ("turn", 360.)]
                .iter()
                .find_map(|(unit, s)| v.strip_suffix(unit).map(|n| (n, *s)))
                .unwrap_or((v, 1.));
            Orient::Angle(number(n).map_err(|_| unsupported("orient"))? * scale)
        }
    })
}

type Found = Vec<(NodeId, [Option<Option<String>>; 3])>;

pub(super) fn collect(doc: &mut Document, root: NodeId, ids: &HashMap<String, NodeId>) -> Result<Markers> {
    let mut found = Vec::new();
    let mut markers = Markers::default();
    walk(doc, root, &mut found, &mut markers)?;
    for (node, names) in found {
        let decls = names.map(|n| {
            n.map(|name| {
                name.and_then(|name| ids.get(&name).copied())
                    .filter(|id| markers.defs.contains_key(id))
            })
        });
        markers.decls.insert(node, decls);
    }
    Ok(markers)
}

fn walk(doc: &mut Document, id: NodeId, found: &mut Found, out: &mut Markers) -> Result<()> {
    let Some(e) = doc.element_mut(id) else { return Ok(()) };
    let mut names: [Option<Option<String>>; 3] = Default::default();
    if let Some(v) = take(e, "marker") {
        let r = reference(&v)?;
        names = [r.clone(), r.clone(), r];
    }
    for (slot, key) in ["marker-start", "marker-mid", "marker-end"].into_iter().enumerate() {
        if let Some(v) = take(e, key)
            && let Some(r) = reference(&v)?
        {
            names[slot] = Some(r);
        }
    }
    if names.iter().any(Option::is_some) {
        found.push((id, names));
    }
    if e.name.ns == Namespace::Svg && e.name.local == "marker" {
        let visible = allows_overflow(e);
        take(e, "overflow");
        let units = take(e, "markerUnits");
        let def = Def {
            user_space: match units.as_deref().map(str::trim) {
                None | Some("strokeWidth") => false,
                Some("userSpaceOnUse") => true,
                _ => return Err(unsupported("markerUnits")),
            },
            width: take(e, "markerWidth"),
            height: take(e, "markerHeight"),
            ref_x: take(e, "refX"),
            ref_y: take(e, "refY"),
            orient: orient(take(e, "orient").as_deref())?,
            visible,
        };
        out.defs.insert(id, def);
    }
    let children: Vec<_> = doc.children(id).collect();
    for child in children {
        walk(doc, child, found, out)?;
    }
    Ok(())
}

struct Vertex {
    at: Point,
    into: Option<Point>,
    out: Option<Point>,
}
impl Vertex {
    /// The marker direction in degrees: the bisector where a segment enters and
    /// another leaves, otherwise the one direction there is.
    fn angle(&self) -> f32 {
        let unit = |p: Point| {
            let l = p.x.hypot(p.y);
            Point::from_xy(p.x / l, p.y / l)
        };
        let d = match (self.into, self.out) {
            (Some(a), Some(b)) => {
                let (a, b) = (unit(a), unit(b));
                let sum = Point::from_xy(a.x + b.x, a.y + b.y);
                if sum.x.hypot(sum.y) < 1e-6 { a } else { sum }
            }
            (Some(a), None) | (None, Some(a)) => a,
            (None, None) => Point::from_xy(1., 0.),
        };
        d.y.atan2(d.x).to_degrees()
    }
}

fn direction(candidates: &[Point]) -> Option<Point> {
    candidates.iter().copied().find(|p| p.x.hypot(p.y) > 1e-6)
}
fn sub(a: Point, b: Point) -> Point {
    Point::from_xy(a.x - b.x, a.y - b.y)
}

/// The path's vertices with the directions entering and leaving each.
fn vertices(path: &Path) -> Vec<Vertex> {
    let mut v: Vec<Vertex> = Vec::new();
    let mut start = 0;
    let mut cur = Point::zero();
    let edge = |v: &mut Vec<Vertex>, cur: &mut Point, to: Point, out: Option<Point>, into: Option<Point>| {
        if let Some(last) = v.last_mut()
            && last.out.is_none()
        {
            last.out = out;
        }
        v.push(Vertex {
            at: to,
            into,
            out: None,
        });
        *cur = to;
    };
    for seg in path.segments() {
        match seg {
            PathSegment::MoveTo(p) => {
                v.push(Vertex {
                    at: p,
                    into: None,
                    out: None,
                });
                start = v.len() - 1;
                cur = p;
            }
            PathSegment::LineTo(p) => {
                let d = direction(&[sub(p, cur)]);
                edge(&mut v, &mut cur, p, d, d)
            }
            PathSegment::QuadTo(c, p) => {
                let out = direction(&[sub(c, cur), sub(p, cur)]);
                let into = direction(&[sub(p, c), sub(p, cur)]);
                edge(&mut v, &mut cur, p, out, into)
            }
            PathSegment::CubicTo(a, b, p) => {
                let out = direction(&[sub(a, cur), sub(b, cur), sub(p, cur)]);
                let into = direction(&[sub(p, b), sub(p, a), sub(p, cur)]);
                edge(&mut v, &mut cur, p, out, into)
            }
            PathSegment::Close => {
                // Closing adds a vertex back at the subpath's start; the start
                // and that vertex then share the closed corner's bisector.
                let s = v[start].at;
                let d = direction(&[sub(s, cur)]);
                edge(&mut v, &mut cur, s, d, d);
                let last = v.len() - 1;
                if last != start {
                    v[last].out = v[start].out;
                    v[start].into = v[last].into;
                }
            }
        }
    }
    v
}

/// `refX`/`refY`: a keyword (fractions 0, ½, 1 of the box starting at `origin`)
/// or a length, percentages taken of `basis`.
fn reference_coord(v: Option<&str>, keywords: [&str; 3], origin: f32, size: f32, basis: f32) -> Result<f32> {
    let v = v.unwrap_or("0").trim();
    match keywords.iter().position(|k| *k == v) {
        Some(k) => Ok(origin + size * k as f32 / 2.),
        None => length(v, basis),
    }
}

/// The points, in order, where one arc command of `d` was split into cubics. Empty
/// when `d` has no arc or its commands cannot be matched up.
fn arc_joins(d: &str) -> Vec<Point> {
    use zeno::{Command, PathData};
    let Some(d) = geometry::explicit_arcs(d) else {
        return Vec::new();
    };
    let all: Vec<Command> = d.as_str().commands().collect();
    let end = |c: &Command| match c {
        Command::MoveTo(p) | Command::LineTo(p) | Command::QuadTo(_, p) | Command::CurveTo(_, _, p) => Some(*p),
        Command::Close => None,
    };
    let mut chunks = Vec::new();
    for (i, c) in d.char_indices() {
        if c.is_ascii_alphabetic() && c != 'e' && c != 'E' {
            chunks.push(i);
        }
    }
    let (mut idx, mut cur, mut start) = (0, Point::zero(), Point::zero());
    let mut joins = Vec::new();
    for (k, &from) in chunks.iter().enumerate() {
        let chunk = &d[from..chunks.get(k + 1).copied().unwrap_or(d.len())];
        // Counted alone from the current point: arcs and repeats do not depend on
        // what came before, only their control points do.
        let alone = format!("M{} {}{}", cur.x, cur.y, chunk);
        let n = alone.as_str().commands().count().saturating_sub(1);
        let Some(cmds) = all.get(idx..idx + n) else {
            return Vec::new();
        };
        if matches!(chunk.as_bytes()[0], b'a' | b'A') {
            joins.extend(
                cmds[..n.saturating_sub(1)]
                    .iter()
                    .filter_map(end)
                    .map(|p| Point::from_xy(p.x, p.y)),
            );
        }
        for c in cmds {
            match end(c) {
                Some(p) => {
                    cur = Point::from_xy(p.x, p.y);
                    if matches!(c, Command::MoveTo(_)) {
                        start = cur;
                    }
                }
                None => cur = start,
            }
        }
        idx += n;
    }
    if idx == all.len() { joins } else { Vec::new() }
}

impl<'a> Renderer<'a> {
    /// Draw the markers a shape references, after the shape itself.
    pub(super) fn plan_markers(
        &mut self,
        id: NodeId,
        dest: &mut Plan,
        ctx: Context<'a>,
        path: &Path,
        clip: Rect,
        depth: usize,
    ) -> Result<()> {
        let scene = self.scene;
        let refs = ctx.markers;
        if refs.iter().all(Option::is_none) {
            return Ok(());
        }
        // The shape's computed stroke width, inherited through any `use` instance.
        let stroke = ctx.stroke_width();
        let mut vertices = vertices(path);
        // An arc reaches the renderer as several cubics: drop the joins inside one,
        // so mid markers sit only at the path's own segment boundaries.
        if let Some(d) = scene.doc.element(id).and_then(|e| e.attr("d")) {
            let mut joins = arc_joins(d).into_iter().peekable();
            let mut i = 0;
            vertices.retain(|v| {
                i += 1;
                let inner = i > 1 && joins.peek().is_some_and(|j| *j == v.at);
                if inner {
                    joins.next();
                }
                !inner
            });
        }
        // The referencing shape's box, for context paint in objectBoundingBox units.
        let path_box = path.compute_tight_bounds();
        let n = vertices.len();
        for (i, vertex) in vertices.iter().enumerate() {
            for (slot, r) in refs.iter().enumerate() {
                let applies = match slot {
                    0 => i == 0,
                    1 => i > 0 && i + 1 < n,
                    _ => i + 1 == n,
                };
                if applies && let Some(marker) = *r {
                    self.plan_marker(marker, slot == 0, vertex, stroke, path_box, dest, ctx, clip, depth)?;
                }
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn plan_marker(
        &mut self,
        marker: NodeId,
        start: bool,
        vertex: &Vertex,
        stroke: f32,
        path_box: Option<Rect>,
        dest: &mut Plan,
        ctx: Context<'a>,
        clip: Rect,
        depth: usize,
    ) -> Result<()> {
        let scene = self.scene;
        let def = &scene.markers.defs[&marker];
        let e = scene.doc.element(marker).unwrap();
        let w = length(def.width.as_deref().unwrap_or("3"), ctx.size[0])?;
        let h = length(def.height.as_deref().unwrap_or("3"), ctx.size[1])?;
        if w <= 0. || h <= 0. {
            return Ok(());
        }
        // The marker's own viewport: its viewBox and preserveAspectRatio map the
        // contents into markerWidth by markerHeight.
        let mut view = Context::new([w, h]);
        if !view.viewport(e, None)? {
            return Ok(());
        }
        // Keywords resolve against the viewBox, or the marker box without one.
        let [ox, oy, bw, bh] = view_box(e)?.unwrap_or([0., 0., w, h]);
        let mut reference = [Point::from_xy(
            reference_coord(def.ref_x.as_deref(), ["left", "center", "right"], ox, bw, view.size[0])?,
            reference_coord(def.ref_y.as_deref(), ["top", "center", "bottom"], oy, bh, view.size[1])?,
        )];
        view.ts.map_points(&mut reference);
        let angle = match def.orient {
            Orient::Auto => vertex.angle(),
            Orient::AutoStartReverse if start => vertex.angle() + 180.,
            Orient::AutoStartReverse => vertex.angle(),
            Orient::Angle(a) => a,
        };
        let scale = if def.user_space { 1. } else { stroke };
        let base = ctx
            .ts
            .pre_translate(vertex.at.x, vertex.at.y)
            .pre_concat(Transform::from_rotate(angle))
            .pre_scale(scale, scale)
            .pre_translate(-reference[0].x, -reference[0].y);
        // Contents inherit from the marker's ancestors, not the referencing shape
        // (SVG 2 §11.6.4): cascade the chain from the root down to the marker.
        let mut chain: Vec<_> = std::iter::successors(Some(marker), |n| scene.doc.parent(*n))
            .filter(|n| scene.doc.element(*n).is_some())
            .collect();
        chain.reverse();
        let mut inner = Context::new(ctx.size);
        // context-fill and context-stroke name the referencing shape's paint.
        inner.paint_context = Some(ctx.as_paint_context(path_box));
        for node in chain {
            inner.apply(scene.doc.element(node).unwrap())?;
            scene.markers.cascade(node, &mut inner.markers);
        }
        inner.ts = base.pre_concat(view.ts);
        inner.size = view.size;
        let mut masks = Vec::new();
        if !def.visible {
            let rect = Rect::from_xywh(0., 0., w, h).ok_or_else(|| unsupported("marker"))?;
            let path = PathBuilder::from_rect(rect)
                .transform(base)
                .ok_or_else(|| unsupported("transform-range"))?;
            if path.bounds().intersect(&clip).is_none() {
                return Ok(());
            }
            masks.push(vec![path]);
        }
        let mut layer = Plan::default();
        let target = if masks.is_empty() { &mut *dest } else { &mut layer };
        for child in scene.doc.children(marker) {
            self.plan_node(child, target, inner, clip, depth + 1, (None, &mut Vec::new()))?;
        }
        if !masks.is_empty() {
            self.push_layer(dest, layer, 1., masks, None)?;
        }
        Ok(())
    }
}
