//! What was painted where, for finding what is under a point. The painter writes it down as it
//! goes, so what is found is what is painted topmost.

use lhtml_display_list::{FillRule, Point, Rect, Sides, sticky_offset};
use lhtml_dom::NodeId;
use lhtml_layout::{Affine, Rect as LayoutRect};

use crate::{Round, rect};

/// The boxes and texts of a page in the order they were painted.
#[derive(Clone, Debug)]
pub struct Hits {
    spots: Vec<Spot>,
    /// Each one's outer place comes before it.
    places: Vec<Place>,
    clips: Vec<Clip>,
    /// Each one's outer polygon comes before it.
    polygons: Vec<Polygon>,
    /// The scroll containers, each with the one around it.
    scrollers: Vec<(NodeId, Option<usize>)>,
    viewport: Rect,
}

/// A box or a text, in the coordinates of its place.
#[derive(Clone, Debug)]
struct Spot {
    node: NodeId,
    rect: LayoutRect,
    /// Where the insides start: a box's content box, a text's line.
    origin: (f32, f32),
    place: u32,
    clip: u32,
    /// The innermost `clip-path` polygon around it.
    polygon: Option<u32>,
    /// The innermost scroll container around it.
    scroller: Option<u32>,
    kind: Kind,
}

#[derive(Clone, Debug, PartialEq)]
enum Kind {
    /// A box with its rounded corners (an index in the clips).
    Box { round: Option<u32>, transparent: bool },
    /// The content of a replaced box, which is painted later than its border.
    Content { transparent: bool },
    /// A text, with the way back to where its cell is upright.
    Text { back: Option<Affine> },
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Clip {
    area: Option<LayoutRect>,
    rounds: Vec<Round>,
}

/// A polygon that cuts what is in it, in the coordinates of its place.
#[derive(Clone, Debug)]
struct Polygon {
    points: Vec<Point>,
    rule: FillRule,
    around: Option<u32>,
    place: u32,
}

impl Polygon {
    /// Whether the point is inside by the fill rule: which way, and how often, the edges to its
    /// left go past it.
    fn holds(&self, (x, y): (f32, f32)) -> bool {
        let (x, y) = (f64::from(x), f64::from(y));
        let last = self.points.last().copied().unwrap_or_default();
        let before = std::iter::once(&last).chain(&self.points);
        let mut winding = 0;
        for (a, b) in before.zip(&self.points) {
            let [x0, y0, x1, y1] = [a.x, a.y, b.x, b.y].map(f64::from);
            if (y0 <= y) != (y1 <= y) && x0 + (y - y0) / (y1 - y0) * (x1 - x0) <= x {
                winding += if y1 > y0 { 1 } else { -1 };
            }
        }
        match self.rule {
            FillRule::NonZero => winding != 0,
            FillRule::EvenOdd => winding % 2 != 0,
        }
    }
}

/// What maps a part of the page to where it is seen.
#[derive(Clone, Debug)]
struct Place {
    around: u32,
    /// The clip around it, in the coordinates of the outer place.
    clip: u32,
    how: How,
}

#[derive(Clone, Copy, Debug)]
enum How {
    Canvas,
    /// A transform and the way back.
    Moved(Affine, Affine),
    /// The viewport holds it.
    Fixed,
    /// It keeps in the viewport when the host scrolls the page.
    Sticky(Rect, Sides<Option<f32>>, Rect),
}

/// Something under a point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Under {
    pub node: NodeId,
    /// The point from the corner of the box's content, or of the text's line.
    pub at: (f32, f32),
    /// `pointer-events: none`: only what the box shows inside can be meant (an inline SVG's
    /// elements), otherwise what is behind it.
    pub transparent: bool,
    index: usize,
}

/// A box as painted.
#[derive(Clone, Copy, Debug)]
pub struct PaintedBox {
    pub node: NodeId,
    /// Its border box before the transforms around it.
    pub border: LayoutRect,
    /// The upright limits of where it is seen, on a page that the host did not scroll.
    pub seen: LayoutRect,
}

fn inside(r: &LayoutRect, (x, y): (f32, f32)) -> bool {
    x >= r.x && x < r.right() && y >= r.y && y < r.bottom()
}

impl Round {
    fn holds(&self, (x, y): (f32, f32)) -> bool {
        let r = &self.rect;
        let (right, bottom) = (r.x + r.width, r.y + r.height);
        if x < r.x || x >= right || y < r.y || y >= bottom {
            return false;
        }
        // how far the point is into each corner's quarter, as a share of the radius
        let corner = |dx: f32, dy: f32, size: lhtml_display_list::Size| {
            let (dx, dy) = (size.width - dx, size.height - dy);
            dx <= 0. || dy <= 0. || (dx / size.width).hypot(dy / size.height) <= 1.
        };
        corner(x - r.x, y - r.y, self.radii.top_left)
            && corner(right - x, y - r.y, self.radii.top_right)
            && corner(right - x, bottom - y, self.radii.bottom_right)
            && corner(x - r.x, bottom - y, self.radii.bottom_left)
    }
}

impl Clip {
    fn holds(&self, at: (f32, f32)) -> bool {
        self.area.is_none_or(|area| inside(&area, at)) && self.rounds.iter().all(|r| r.holds(at))
    }
}

impl Default for Hits {
    fn default() -> Self {
        Hits::new(Rect::new(0., 0., 0., 0.))
    }
}

impl Hits {
    pub(crate) fn new(viewport: Rect) -> Self {
        Hits {
            spots: Vec::new(),
            places: vec![Place {
                around: 0,
                clip: 0,
                how: How::Canvas,
            }],
            clips: vec![Clip::default()],
            polygons: Vec::new(),
            scrollers: Vec::new(),
            viewport,
        }
    }

    /// What is under a point of the drawing, topmost first, until `pick` takes one. `scroll` is
    /// how far the host has scrolled the drawing: what the viewport holds is found where the
    /// host shows it.
    pub fn find<T>(&self, at: (f32, f32), scroll: (f32, f32), mut pick: impl FnMut(Under) -> Option<T>) -> Option<T> {
        if self.spots.is_empty() || !(at.0.is_finite() && at.1.is_finite()) {
            return None;
        }
        let mut points: Vec<Option<(f32, f32)>> = Vec::with_capacity(self.places.len());
        for place in &self.places {
            let outer = match place.how {
                How::Canvas => Some(at),
                _ => points[place.around as usize],
            };
            points.push(
                outer
                    .filter(|&p| self.clips[place.clip as usize].holds(p))
                    .map(|p| self.back(place, p, scroll)),
            );
        }
        // each polygon is asked once, however much is in it
        let mut shown: Vec<bool> = Vec::with_capacity(self.polygons.len());
        for polygon in &self.polygons {
            let around = polygon.around.is_none_or(|p| shown[p as usize]);
            shown.push(around && points[polygon.place as usize].is_some_and(|p| polygon.holds(p)));
        }
        self.spots.iter().enumerate().rev().find_map(|(index, spot)| {
            let p = points[spot.place as usize]?;
            if spot.polygon.is_some_and(|p| !shown[p as usize]) {
                return None;
            }
            let (own, transparent) = match &spot.kind {
                Kind::Text { back } => (inside(&spot.rect, back.map_or(p, |back| back.apply(p.0, p.1))), false),
                Kind::Content { transparent } => (inside(&spot.rect, p), *transparent),
                Kind::Box { round, transparent } => (
                    inside(&spot.rect, p) && round.is_none_or(|r| self.clips[r as usize].holds(p)),
                    *transparent,
                ),
            };
            if !own || !self.clips[spot.clip as usize].holds(p) {
                return None;
            }
            pick(Under {
                node: spot.node,
                at: (p.0 - spot.origin.0, p.1 - spot.origin.1),
                transparent,
                index,
            })
        })
    }

    /// The scroll containers that a wheel over `under` moves, outermost first: those of its
    /// containing blocks, and the box itself.
    pub fn scrollers(&self, under: &Under) -> Vec<NodeId> {
        let spot = &self.spots[under.index];
        let own = self.scrollers.iter().position(|&(n, _)| n == spot.node);
        let mut next = own.or(spot.scroller.map(|s| s as usize));
        let mut chain = Vec::new();
        while let Some(index) = next {
            let (node, around) = self.scrollers[index];
            chain.push(node);
            next = around;
        }
        chain.reverse();
        chain
    }

    /// The boxes in the order they were painted.
    pub fn boxes(&self) -> impl Iterator<Item = PaintedBox> + '_ {
        self.box_spots().map(|spot| PaintedBox {
            node: spot.node,
            border: spot.rect,
            seen: self.seen(spot, spot.rect, (0., 0.)),
        })
    }

    /// The upright limits of where a node's first box is seen.
    pub fn first_box(&self, node: NodeId, scroll: (f32, f32)) -> Option<LayoutRect> {
        let spot = self.box_spots().find(|s| s.node == node)?;
        Some(self.seen(spot, spot.rect, scroll))
    }

    /// The same of a node's own texts, in the order they were painted.
    pub fn texts(&self, node: NodeId, scroll: (f32, f32)) -> impl Iterator<Item = LayoutRect> + '_ {
        self.spots
            .iter()
            .filter(move |s| s.node == node)
            .filter_map(move |spot| {
                let Kind::Text { back } = &spot.kind else { return None };
                let sheared = back
                    .and_then(|b| b.inverse())
                    .map_or(spot.rect, |m| m.bounds(spot.rect));
                Some(self.seen(spot, sheared, scroll))
            })
    }

    /// A point where a node's first box was laid out, before what moves the box.
    pub fn local(&self, node: NodeId, at: (f32, f32), scroll: (f32, f32)) -> Option<(f32, f32)> {
        let spot = self.box_spots().find(|s| s.node == node)?;
        Some(
            self.around(spot.place)
                .iter()
                .rev()
                .fold(at, |p, place| self.back(place, p, scroll)),
        )
    }

    fn box_spots(&self) -> impl Iterator<Item = &Spot> {
        self.spots.iter().filter(|s| matches!(s.kind, Kind::Box { .. }))
    }

    /// A place and those around it, innermost first.
    fn around(&self, place: u32) -> Vec<&Place> {
        let mut index = place as usize;
        let mut places = Vec::new();
        while index != 0 {
            places.push(&self.places[index]);
            index = self.places[index].around as usize;
        }
        places
    }

    fn seen(&self, spot: &Spot, r: LayoutRect, scroll: (f32, f32)) -> LayoutRect {
        self.around(spot.place).into_iter().fold(r, |r, place| match place.how {
            How::Moved(there, _) => there.bounds(r),
            _ => {
                let by = self.shift(place, scroll);
                r.translate(by.0, by.1)
            }
        })
    }

    /// How far a place moves on the drawing when the host scrolls it.
    fn shift(&self, place: &Place, scroll: (f32, f32)) -> (f32, f32) {
        match place.how {
            How::Canvas | How::Moved(..) => (0., 0.),
            How::Fixed => scroll,
            How::Sticky(..) if scroll == (0., 0.) => (0., 0.),
            How::Sticky(border, ref insets, bounds) => {
                let v = self.viewport;
                let port = Rect::new(v.x + scroll.0, v.y + scroll.1, v.width, v.height);
                let (was, is) = (
                    sticky_offset(border, insets, bounds, v),
                    sticky_offset(border, insets, bounds, port),
                );
                (is.x - was.x, is.y - was.y)
            }
        }
    }

    fn back(&self, place: &Place, (x, y): (f32, f32), scroll: (f32, f32)) -> (f32, f32) {
        match place.how {
            How::Moved(_, back) => back.apply(x, y),
            _ => {
                let by = self.shift(place, scroll);
                (x - by.0, y - by.1)
            }
        }
    }
}

/// The painter's side: where it is, and what it writes down.
#[derive(Default)]
pub(crate) struct Recorder {
    pub hits: Hits,
    /// The place of what is being painted, and the polygon it is in.
    place: u32,
    polygon: Option<u32>,
}

impl Recorder {
    pub fn new(viewport: LayoutRect) -> Self {
        Recorder {
            hits: Hits::new(rect(viewport)),
            place: 0,
            polygon: None,
        }
    }

    /// Enters a place, `area` and `rounds` clipping it from outside. The answer goes to
    /// [`leave`](Self::leave).
    fn enter(&mut self, how: How, area: Option<LayoutRect>, rounds: impl Iterator<Item = Round>) -> u32 {
        let clip = self.clip(area, rounds);
        self.hits.places.push(Place {
            // what the viewport holds does not move with anything around it
            around: if matches!(how, How::Fixed) { 0 } else { self.place },
            clip,
            how,
        });
        std::mem::replace(&mut self.place, self.hits.places.len() as u32 - 1)
    }

    pub fn transform(
        &mut self,
        (there, back): (Affine, Affine),
        area: Option<LayoutRect>,
        rounds: impl Iterator<Item = Round>,
    ) -> u32 {
        self.enter(How::Moved(there, back), area, rounds)
    }

    pub fn fixed(&mut self) -> u32 {
        self.enter(How::Fixed, None, std::iter::empty())
    }

    pub fn sticky(&mut self, border: Rect, insets: Sides<Option<f32>>, bounds: Rect) -> u32 {
        self.enter(How::Sticky(border, insets, bounds), None, std::iter::empty())
    }

    pub fn leave(&mut self, outer: u32) {
        self.place = outer;
    }

    /// Goes inside a polygon. The answer goes to [`leave_polygon`](Self::leave_polygon).
    pub fn enter_polygon(&mut self, points: Vec<Point>, rule: FillRule) -> Option<u32> {
        self.hits.polygons.push(Polygon {
            points,
            rule,
            around: self.polygon,
            place: self.place,
        });
        self.polygon.replace(self.hits.polygons.len() as u32 - 1)
    }

    pub fn leave_polygon(&mut self, outer: Option<u32>) {
        self.polygon = outer;
    }

    /// The index of a clip; neighbours mostly share the last one.
    fn clip(&mut self, area: Option<LayoutRect>, rounds: impl Iterator<Item = Round>) -> u32 {
        let clip = Clip {
            area,
            rounds: rounds.collect(),
        };
        let clips = &mut self.hits.clips;
        if clip == clips[0] {
            return 0;
        }
        if clips.last() != Some(&clip) {
            clips.push(clip);
        }
        clips.len() as u32 - 1
    }

    fn spot(&mut self, node: NodeId, around: Around, rect: LayoutRect, origin: (f32, f32), kind: Kind) {
        let clip = self.clip(around.area, around.rounds.into_iter().flatten());
        self.hits.spots.push(Spot {
            node,
            rect,
            origin,
            place: self.place,
            clip,
            polygon: self.polygon,
            scroller: around.scroller.map(|s| s as u32),
            kind,
        });
    }

    pub fn boxed(
        &mut self,
        node: NodeId,
        around: Around,
        border: LayoutRect,
        origin: (f32, f32),
        round: Option<Round>,
        transparent: bool,
    ) {
        let round = round.map(|r| self.clip(None, std::iter::once(r)));
        self.spot(node, around, border, origin, Kind::Box { round, transparent });
    }

    pub fn content(&mut self, node: NodeId, around: Around, content: LayoutRect, transparent: bool) {
        let origin = (content.x, content.y);
        self.spot(node, around, content, origin, Kind::Content { transparent });
    }

    pub fn text(&mut self, node: NodeId, around: Around, cell: LayoutRect, shear: Affine, origin: (f32, f32)) {
        let back = (shear != Affine::IDENTITY).then(|| shear.inverse()).flatten();
        self.spot(node, around, cell, origin, Kind::Text { back });
    }

    pub fn finish(mut self, scrollers: impl Iterator<Item = (NodeId, Option<usize>)>) -> Hits {
        self.hits.scrollers = scrollers.collect();
        self.hits
    }
}

/// What clips and scrolls something that is painted.
#[derive(Clone, Copy)]
pub(crate) struct Around {
    pub area: Option<LayoutRect>,
    pub rounds: [Option<Round>; crate::MAX_ROUNDS],
    pub scroller: Option<usize>,
}
