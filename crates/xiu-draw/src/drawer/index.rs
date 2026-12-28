//! Where the items of a list are, so that a frame looks only at those near the window. An area may be larger than what
//! is painted there and never smaller: what is left out would not have changed a pixel.
use super::frame::Spaces;
use super::*;
use crate::{
    geometry::Affine,
    page_text::{PAGE_HEIGHT, PAGE_WIDTH, raster_scale},
};
use lhtml_display_list::{DisplayItem, Rect, TextRun};

/// Left, top, right and bottom.
type Area = [f32; 4];
const NOWHERE: Area = [
    f32::INFINITY,
    f32::INFINITY,
    f32::NEG_INFINITY,
    f32::NEG_INFINITY,
];
const EVERYWHERE: Area = [
    f32::NEG_INFINITY,
    f32::NEG_INFINITY,
    f32::INFINITY,
    f32::INFINITY,
];
/// So many items one after the other are left out with one look.
const BLOCK: usize = 64;

fn union(a: Area, b: Area) -> Area {
    [
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[2].max(b[2]),
        a[3].max(b[3]),
    ]
}

fn apart(a: Area, b: Area) -> bool {
    a[0] > b[2] || a[2] < b[0] || a[1] > b[3] || a[3] < b[1]
}

/// The area around these points, and all there is when a number has no end.
fn around(points: [[f64; 2]; 4]) -> Area {
    if !points.iter().flatten().all(|v| v.is_finite()) {
        return EVERYWHERE;
    }
    points.iter().fold(NOWHERE, |area, &[x, y]| {
        let (x, y) = (x as f32, y as f32);
        union(area, [x, y, x, y])
    })
}

fn of(r: &Rect) -> Area {
    [r.x, r.y, r.x + r.width, r.y + r.height]
}

/// What a group paints, given what is in it, where a clip lets it through. When the two are apart, they can still share
/// a pixel, so a place at the edge stays.
fn clipped(inside: Area, rect: &Rect) -> Area {
    if inside == NOWHERE {
        return NOWHERE;
    }
    let clip = of(rect);
    let (left, top) = (inside[0].max(clip[0]), inside[1].max(clip[1]));
    [
        left,
        top,
        inside[2].min(clip[2]).max(left),
        inside[3].min(clip[3]).max(top),
    ]
}

/// No bitmap of a glyph is larger than a page of the atlas, and it starts within two ems of its place.
fn ink(run: &TextRun, factor: f32) -> Area {
    if run.glyphs.is_empty() {
        return NOWHERE;
    }
    if !factor.is_normal() {
        return EVERYWHERE;
    }
    let places = run.glyphs.iter().fold(NOWHERE, |area, g| {
        let (x, y) = (run.origin.x + g.x, run.origin.y + g.y);
        union(area, [x, y, x, y])
    });
    let across = f32::from(PAGE_WIDTH) / factor + 2. * run.size;
    let down = f32::from(PAGE_HEIGHT) / factor + 2. * run.size;
    [
        places[0] - across,
        places[1] - down,
        places[2] + across,
        places[3] + down,
    ]
}

/// The places of a list's items at one scale, for as many frames as the list stays the same.
pub struct Index {
    scale: f32,
    /// For what starts a group, the area of the whole group. Each is in the space around the item.
    areas: Vec<Area>,
    /// The item after this one, or after the group that it starts.
    ends: Vec<u32>,
    blocks: Vec<Area>,
}

impl Index {
    /// Looks for faults in the list as well, so a draw with the index does not.
    pub fn new(list: &DisplayList, scale: f32) -> Result<Self, DrawError> {
        struct Group {
            start: usize,
            inside: Area,
            space: Affine,
        }
        check_list(list)?;
        let root = Affine::root(scale, [0.; 2], [0; 2]);
        let mut areas = Vec::with_capacity(list.items.len());
        let mut ends: Vec<u32> = (1..=list.items.len() as u32).collect();
        let mut open = vec![Group {
            start: 0,
            inside: NOWHERE,
            space: root,
        }];
        for (i, item) in list.items.iter().enumerate() {
            let space = open.last().unwrap().space;
            let mut start = |space| {
                open.push(Group {
                    start: i,
                    inside: NOWHERE,
                    space,
                });
                NOWHERE
            };
            let area = match item {
                DisplayItem::Rect { rect, .. }
                | DisplayItem::Border { rect, .. }
                | DisplayItem::Image { rect, .. } => of(rect),
                DisplayItem::Text(run) => ink(run, raster_scale(space.0)),
                DisplayItem::PushTransform { matrix } => start(space.then(*matrix)),
                DisplayItem::PushFixed { .. } => start(root),
                DisplayItem::PushClip { .. }
                | DisplayItem::PushScrollFrame { .. }
                | DisplayItem::PushSticky { .. }
                | DisplayItem::PushStackingContext { .. }
                | DisplayItem::PushPolygonClip { .. } => start(space),
                DisplayItem::PopClip
                | DisplayItem::PopScrollFrame
                | DisplayItem::PopSticky
                | DisplayItem::PopStackingContext
                | DisplayItem::PopPolygonClip
                | DisplayItem::PopTransform
                | DisplayItem::PopFixed => {
                    let group = open.pop().unwrap();
                    let inside = group.inside;
                    let whole = match &list.items[group.start] {
                        DisplayItem::PushTransform { matrix } if inside != NOWHERE => {
                            let [a, b, c, d, e, f] = matrix.map(f64::from);
                            let [left, top, right, bottom] = inside.map(f64::from);
                            around(
                                [[left, top], [right, top], [left, bottom], [right, bottom]]
                                    .map(|[x, y]| [a * x + c * y + e, b * x + d * y + f]),
                            )
                        }
                        DisplayItem::PushClip { rect, .. }
                        | DisplayItem::PushScrollFrame { clip: rect, .. } => clipped(inside, rect),
                        // Where these are depends on how far the page is scrolled.
                        DisplayItem::PushFixed { .. }
                        | DisplayItem::PushSticky { frame: None, .. } => EVERYWHERE,
                        _ => inside,
                    };
                    areas[group.start] = whole;
                    ends[group.start] = i as u32 + 1;
                    let around = open.last_mut().unwrap();
                    around.inside = union(around.inside, whole);
                    // An end is never left out alone.
                    areas.push(EVERYWHERE);
                    continue;
                }
                // The drawer has no drawing for it, and says so when it comes to it.
                #[allow(unreachable_patterns)]
                _ => EVERYWHERE,
            };
            areas.push(area);
            let around = open.last_mut().unwrap();
            around.inside = union(around.inside, area);
        }
        let blocks = (0..list.items.len() / BLOCK)
            .map(|block| {
                let (mut i, end) = (block * BLOCK, (block + 1) * BLOCK);
                let mut area = NOWHERE;
                while i < end {
                    area = union(area, areas[i]);
                    i = ends[i] as usize;
                }
                if i == end { area } else { EVERYWHERE }
            })
            .collect();
        Ok(Self {
            scale,
            areas,
            ends,
            blocks,
        })
    }

    pub(super) fn fits(&self, list: &DisplayList, scale: f32) -> bool {
        self.scale == scale && self.areas.len() == list.items.len()
    }
}

/// What of a space can be in the window, with some pixels around it: edges are smoothed, glyphs go to whole pixels, and
/// numbers far from the start of a page are rounded.
fn seen(space: Affine, viewport: Bounds) -> Area {
    let [a, b, c, d, e, f] = space.0.map(f64::from);
    let det = a * d - b * c;
    let [left, top] = [viewport.x, viewport.y].map(f64::from);
    let (right, bottom) = (left + f64::from(viewport.w), top + f64::from(viewport.h));
    let back = |[across, down]: [f64; 2]| {
        let (left, top) = (left - across, top - down);
        let (right, bottom) = (right + across, bottom + down);
        around(
            [[left, top], [right, top], [left, bottom], [right, bottom]].map(|[x, y]| {
                let (x, y) = (x - e, y - f);
                [(d * x - c * y) / det, (a * y - b * x) / det]
            }),
        )
    };
    let near = back([3.; 2]).map(f64::from);
    let far = |axis: usize| near[axis].abs().max(near[axis + 2].abs());
    let room = |across: f64, down: f64, offset: f64| {
        let size = across.abs() * far(0) + down.abs() * far(1) + offset.abs();
        3. + 16. * f64::from(f32::EPSILON) * size
    };
    back([room(a, c, e), room(b, d, f)])
}

/// Goes through the items that a window can show, with the space that each is in.
pub(super) struct Walk<'a> {
    list: &'a DisplayList,
    index: Option<&'a Index>,
    spaces: Spaces<'a>,
    viewport: Bounds,
    seen: Area,
    next: usize,
}

impl<'a> Walk<'a> {
    pub fn new(
        list: &'a DisplayList,
        index: Option<&'a Index>,
        root: Affine,
        origin: [f32; 2],
        viewport: Bounds,
    ) -> Self {
        Self {
            list,
            index,
            spaces: Spaces::new(list, root, origin),
            viewport,
            seen: seen(root, viewport),
            next: 0,
        }
    }
}

impl<'a> Iterator for Walk<'a> {
    type Item = (&'a DisplayItem, Affine);

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let i = self.next;
            let item = self.list.items.get(i)?;
            if let Some(index) = self.index {
                if i.is_multiple_of(BLOCK)
                    && index
                        .blocks
                        .get(i / BLOCK)
                        .is_some_and(|&area| apart(area, self.seen))
                {
                    self.next += BLOCK;
                    continue;
                }
                if apart(index.areas[i], self.seen) {
                    self.next = index.ends[i] as usize;
                    continue;
                }
            }
            self.next += 1;
            if !self.spaces.enter(item) {
                return Some((item, self.spaces.now()));
            }
            if self.index.is_some() {
                self.seen = seen(self.spaces.now(), self.viewport);
            }
        }
    }
}
