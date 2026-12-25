//! The transforms of the elements inside an inline SVG: what the cascade computed for
//! `transform`, `translate`, `rotate` and `scale` about `transform-origin`, against the
//! box `transform-box` names (css-transforms-1 §8), as one matrix in the element's parent's
//! user space. The `transform` attribute is part of the cascade (`lhtml_css::hints`).
use crate::loading::{SvgStyleRule, nested_viewport, svg_style_value, view_map};
use lhtml_css::StyleMap;
use lhtml_css::properties::Display;
use lhtml_css::transform::TransformBox;
use lhtml_dom::{Attribute, Document, Namespace, NodeId};
use lhtml_image::svg::{StrokeShape, shape_box, text_boxes};
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;

/// `[a, b, c, d, e, f]`: x' = a x + c y + e, y' = b x + d y + f.
type Matrix = [f64; 6];
/// Left, top, right, bottom.
type Bounds = [f64; 4];

/// How deep a bounding box looks into groups and `use` targets, which can name each other.
const MAX_DEPTH: usize = 32;
/// How many elements the bounding boxes of one SVG look at, over all of them.
const MAX_VISITS: usize = 1 << 14;

pub(crate) struct SvgTransforms<'a> {
    doc: &'a Document,
    root: NodeId,
    styles: &'a StyleMap,
    states: &'a lhtml_css::ElementStates,
    sheet: &'a [SvgStyleRule],
    /// The user size of the root's viewport.
    size: [f32; 2],
    /// The first element of each `id`.
    ids: OnceCell<HashMap<&'a str, NodeId>>,
    matrices: RefCell<HashMap<NodeId, Matrix>>,
    visits: Cell<usize>,
}

fn union(a: Option<Bounds>, b: Option<Bounds>) -> Option<Bounds> {
    match (a, b) {
        (Some(a), Some(b)) => Some([a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]),
        (a, b) => a.or(b),
    }
}

/// The bounding box of `b` seen through `m`.
fn mapped(m: Matrix, b: Bounds) -> Bounds {
    let [l, t, r, d] = b;
    let corners =
        [[l, t], [r, t], [r, d], [l, d]].map(|[x, y]| [m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]]);
    let edge = |axis: usize, pick: fn(f64, f64) -> f64| corners.iter().map(|c| c[axis]).reduce(pick).unwrap();
    [
        edge(0, f64::min),
        edge(1, f64::min),
        edge(0, f64::max),
        edge(1, f64::max),
    ]
}

impl<'a> SvgTransforms<'a> {
    /// `size` is the root's viewport in CSS pixels, before its `viewBox`.
    pub(crate) fn new(
        doc: &'a Document,
        root: NodeId,
        styles: &'a StyleMap,
        states: &'a lhtml_css::ElementStates,
        sheet: &'a [SvgStyleRule],
        size: [f32; 2],
    ) -> Self {
        Self {
            doc,
            root,
            styles,
            states,
            sheet,
            size: view_map(doc, root, size).1,
            ids: OnceCell::new(),
            matrices: RefCell::default(),
            visits: Cell::new(MAX_VISITS),
        }
    }

    /// An element's transform, or `None` without one. All zero when nothing of it shows.
    pub(crate) fn matrix(&self, node: NodeId) -> Option<Matrix> {
        self.matrix_at(node, 0)
    }

    fn matrix_at(&self, node: NodeId, depth: usize) -> Option<Matrix> {
        let style = self.styles.get(node).filter(|s| s.is_transformed())?;
        if let Some(&known) = self.matrices.borrow().get(&node) {
            return Some(known);
        }
        let [l, t, r, b] = match style.transform_box {
            // from the origin of the user space the viewBox makes, wherever the viewBox starts
            TransformBox::ViewBox => {
                let [w, h] = self.viewport(node, 0);
                [0., 0., w.into(), h.into()]
            }
            TransformBox::FillBox | TransformBox::ContentBox => self.bounds(node, false, depth).unwrap_or_default(),
            TransformBox::StrokeBox | TransformBox::BorderBox => self.bounds(node, true, depth).unwrap_or_default(),
        };
        let [a, b, c, d, e, f] = style.transform_matrix((r - l) as f32, (b - t) as f32);
        // about the box's own corner
        let m = [a, b, c, d, e + l - a * l - c * t, f + t - b * l - d * t];
        let shows = [a, b, c, d] != [0.; 4] && m.iter().all(|v| (*v as f32).is_finite());
        let m = if shows { m } else { [0.; 6] };
        self.matrices.borrow_mut().insert(node, m);
        Some(m)
    }

    /// The element of the SVG a `use` names.
    pub(crate) fn use_target(&self, node: NodeId) -> Option<NodeId> {
        let e = self.doc.element(node)?;
        let link = e.attr("href").or_else(|| {
            e.attrs
                .iter()
                .find(|a| a.name.ns == Some(Namespace::XLink) && a.name.local == "href")
                .map(|a| a.value.as_str())
        })?;
        self.by_id(link.trim().strip_prefix('#')?)
    }

    /// The element of the SVG with an `id`.
    pub(crate) fn by_id(&self, id: &str) -> Option<NodeId> {
        let ids = self.ids.get_or_init(|| {
            let mut ids = HashMap::new();
            for n in self.doc.descendants(self.root) {
                if let Some(id) = self.doc.attr(n, "id") {
                    ids.entry(id).or_insert(n);
                }
            }
            ids
        });
        ids.get(id).copied()
    }

    /// The user size of the nearest viewport around an element.
    fn viewport(&self, node: NodeId, depth: usize) -> [f32; 2] {
        let nearest = self.doc.ancestors(node).take_while(|&n| n != self.root).find(|&n| {
            self.doc
                .element(n)
                .is_some_and(|e| e.name.ns == Namespace::Svg && e.name.local == "svg")
        });
        match nearest {
            Some(svg) if depth < MAX_DEPTH => {
                let [_, _, w, h] = nested_viewport(self.doc, svg, self.viewport(svg, depth + 1));
                view_map(self.doc, svg, [w, h]).1
            }
            _ => self.size,
        }
    }

    /// An element's own value of a presentation property: its `style`, the sheets, then
    /// its attribute.
    fn own(&self, node: NodeId, key: &str) -> Option<&'a str> {
        let value = self
            .doc
            .attr(node, "style")
            .and_then(|style| {
                style
                    .split(';')
                    .rev()
                    .filter_map(|d| d.split_once(':'))
                    .find(|(k, _)| k.trim().eq_ignore_ascii_case(key))
                    .map(|(_, v)| v)
            })
            .or_else(|| svg_style_value(self.sheet, self.doc, node, key, Some(self.states)))
            .or_else(|| self.doc.attr(node, key))?;
        Some(value.trim().trim_end_matches("!important").trim())
    }

    fn inherited(&self, node: NodeId, key: &str) -> Option<&'a str> {
        std::iter::once(node)
            .chain(self.doc.ancestors(node).take_while(|&n| n != self.root))
            .chain([self.root])
            .find_map(|n| self.own(n, key).filter(|v| *v != "inherit"))
    }

    /// The stroke that belongs to an element's stroke bounding box.
    fn stroke(&self, node: NodeId) -> Option<StrokeShape> {
        // css-transforms-1 §8: a stroke that does not scale leaves the fill box
        if self.inherited(node, "stroke").is_none_or(|v| v == "none")
            || self.own(node, "vector-effect") == Some("non-scaling-stroke")
        {
            return None;
        }
        let width = match self.inherited(node, "stroke-width") {
            Some(v) => v.trim_end_matches("px").trim().parse().ok()?,
            None => 1.,
        };
        Some(StrokeShape {
            width,
            square_caps: self.inherited(node, "stroke-linecap") == Some("square"),
        })
    }

    /// The bounding box of an element's fill, and with `stroked` of its stroke, in its own
    /// user space: before its own transform, after those of what it holds.
    fn bounds(&self, node: NodeId, stroked: bool, depth: usize) -> Option<Bounds> {
        let left = self.visits.get().checked_sub(1)?;
        self.visits.set(left);
        let e = self.doc.element(node).filter(|e| e.name.ns == Namespace::Svg)?;
        if depth > MAX_DEPTH || self.styles.get(node).is_some_and(|s| s.display == Display::None) {
            return None;
        }
        let inside = |child: NodeId| {
            let b = self.bounds(child, stroked, depth + 1)?;
            Some(match self.matrix_at(child, depth + 1) {
                Some(m) => mapped(m, b),
                None => b,
            })
        };
        let children = || self.doc.children(node).map(inside).fold(None, union);
        match e.name.local.as_str() {
            "g" => children(),
            "svg" => {
                let [x, y, w, h] = nested_viewport(self.doc, node, self.viewport(node, 0));
                if w <= 0. || h <= 0. {
                    return None;
                }
                let (map, _) = view_map(self.doc, node, [w, h]);
                let [l, t, r, b] = mapped(map.map(f64::from), children()?);
                let shown = matches!(self.own(node, "overflow"), Some("visible" | "auto"));
                let [l, t, r, b] = if shown {
                    [l, t, r, b]
                } else {
                    [l.max(0.), t.max(0.), r.min(w.into()), b.min(h.into())]
                };
                let (x, y) = (f64::from(x), f64::from(y));
                (l <= r && t <= b).then_some([l + x, t + y, r + x, b + y])
            }
            "use" => {
                let target = self.use_target(node)?;
                let at = |k| self.own(node, k).and_then(|v| v.trim_end_matches("px").parse().ok());
                let (x, y) = (at("x").unwrap_or(0.), at("y").unwrap_or(0.));
                inside(target).map(|b| mapped([1., 0., 0., 1., x, y], b))
            }
            "text" => {
                let mut around: Vec<NodeId> = self.doc.ancestors(node).take_while(|&n| n != self.root).collect();
                around.push(self.root);
                around.reverse();
                let boxes = text_boxes(self.doc, &around, node, self.viewport(node, 0));
                let all = boxes.into_iter().map(|(_, b)| Some(b.map(f64::from))).fold(None, union);
                let pad = if stroked { self.stroke(node) } else { None }.map_or(0., |s| f64::from(s.width) / 2.);
                all.map(|[l, t, r, b]| [l - pad, t - pad, r + pad, b + pad])
            }
            "rect" | "circle" | "ellipse" | "line" | "polyline" | "polygon" | "path" => {
                // the geometry properties can come from a sheet
                let mut shape = e.clone();
                for key in ["x", "y", "width", "height", "rx", "ry", "cx", "cy", "r"] {
                    if let Some(value) = self.own(node, key) {
                        shape
                            .attrs
                            .retain(|a| a.name.ns.is_some() || a.name.local.as_str() != key);
                        shape.attrs.push(Attribute::new(key, value));
                    }
                }
                shape.attrs.retain(|a| a.name.local != "style");
                let stroke = if stroked { self.stroke(node) } else { None };
                shape_box(&shape, self.viewport(node, 0), stroke).map(|b| b.map(f64::from))
            }
            _ => None,
        }
    }
}
