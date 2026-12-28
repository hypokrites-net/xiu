use super::{index::Walk, *};
use crate::{
    geometry::{Affine, CHUNK_BYTES, COMMAND_BYTES, Shape},
    page_text::{self, GlyphStats, PinnedRun},
    text::PageQuad,
};
use lhtml_display_list::{
    DisplayItem, FillRule, FontDescriptor, Point, Rect, TextRun, polygon_coverage, sticky_offset,
};
use std::{collections::VecDeque, time::Instant};

/// A box that is fixed in the window, or one that sticks to the page and that scrolling moved.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stuck {
    /// The item that starts it.
    pub item: usize,
    pub fixed: bool,
    /// Its border box where the list has it, in document coordinates.
    pub written: Rect,
    /// How far from there it is drawn.
    pub by: [f32; 2],
}

/// The boxes that do not scroll with the page at scroll position `origin`, in painting order.
pub fn stuck(list: &DisplayList, origin: [f32; 2]) -> Vec<Stuck> {
    let mut sticking = Sticking::new(list, origin);
    let mut found = Vec::new();
    for (i, item) in list.items.iter().enumerate() {
        match item {
            DisplayItem::PushSticky { .. } => {
                let (written, _) = sticking.push(item);
                let by = *sticking.open.last().unwrap();
                if by != [0.; 2] {
                    found.push(Stuck {
                        item: i,
                        fixed: false,
                        written,
                        by,
                    });
                }
            }
            DisplayItem::PushFixed { rect } => found.push(Stuck {
                item: i,
                fixed: true,
                written: *rect,
                by: origin,
            }),
            DisplayItem::PopSticky => sticking.pop(),
            _ => {}
        }
    }
    found
}

/// The engine writes a box that sticks to the page as it is before the page is scrolled, since
/// the page's scroll position is the host's. Boxes that stick inside a scroll container are
/// written at the container's own position. As in the engine, a transform around the box does
/// not change where the page's edges are.
struct Sticking<'a> {
    list: &'a DisplayList,
    origin: [f32; 2],
    /// How far each open sticky box is moved, with those around it.
    open: Vec<[f32; 2]>,
}

impl<'a> Sticking<'a> {
    fn new(list: &'a DisplayList, origin: [f32; 2]) -> Self {
        Self {
            list,
            origin,
            open: Vec::new(),
        }
    }

    /// Where the list has the box of a `PushSticky`, and how far it moves in the space around it.
    fn push(&mut self, item: &DisplayItem) -> (Rect, [f32; 2]) {
        let around = self.open.last().copied().unwrap_or_default();
        let DisplayItem::PushSticky {
            frame,
            rect,
            insets,
            bounds,
        } = item
        else {
            unreachable!("only sticky boxes stick")
        };
        let at = |[x, y]: [f32; 2]| {
            let port = Rect::new(x, y, self.list.viewport.width, self.list.viewport.height);
            sticky_offset(*rect, insets, *bounds, port)
        };
        let (mut written, mut own) = (*rect, [0.; 2]);
        if frame.is_none() {
            let start = at([0.; 2]);
            let now = at([self.origin[0] - around[0], self.origin[1] - around[1]]);
            (written.x, written.y) = (rect.x + start.x, rect.y + start.y);
            own = [now.x - start.x, now.y - start.y];
        }
        self.open.push([around[0] + own[0], around[1] + own[1]]);
        (written, own)
    }

    fn pop(&mut self) {
        self.open.pop();
    }
}

/// The space that items are written in, inside all that is open around them.
pub(super) struct Spaces<'a> {
    sticking: Sticking<'a>,
    open: Vec<Affine>,
    /// The page at its start. That is where a fixed box is, and nothing transformed is around it.
    still: Affine,
}

impl<'a> Spaces<'a> {
    pub fn new(list: &'a DisplayList, root: Affine, origin: [f32; 2]) -> Self {
        let [x, y] = origin;
        let still = root.then([1., 0., 0., 1., x, y]);
        Self {
            sticking: Sticking::new(list, origin),
            open: vec![root],
            still,
        }
    }

    pub fn now(&self) -> Affine {
        *self.open.last().unwrap()
    }

    /// Whether the item only changed the space.
    pub fn enter(&mut self, item: &DisplayItem) -> bool {
        let now = self.now();
        match item {
            DisplayItem::PushTransform { matrix } => {
                self.open.push(now.then(*matrix));
            }
            DisplayItem::PushSticky { .. } => {
                let [x, y] = self.sticking.push(item).1;
                self.open.push(now.then([1., 0., 0., 1., x, y]));
            }
            DisplayItem::PushFixed { .. } => self.open.push(self.still),
            DisplayItem::PopSticky => {
                self.sticking.pop();
                self.open.pop();
            }
            DisplayItem::PopTransform | DisplayItem::PopFixed => {
                self.open.pop();
            }
            _ => return false,
        }
        true
    }
}

pub(super) fn pin(
    device: &wgpu::Device,
    cache: &mut GlyphCache,
    list: &DisplayList,
    walk: Walk<'_>,
    rasterizer: &mut dyn PageRasterizer,
    scale: f32,
) -> Result<VecDeque<PinnedRun>, DrawError> {
    let mut runs = VecDeque::new();
    visit_runs(list, walk, |face, run, transform| {
        runs.push_back(page_text::pin_run(
            cache, device, rasterizer, face, run, transform, scale,
        )?);
        Ok(())
    })?;
    Ok(runs)
}

// Keep the preload and pinning transforms identical, including nested scales.
fn visit_runs(
    list: &DisplayList,
    walk: Walk<'_>,
    mut visit: impl FnMut(&FontDescriptor, &TextRun, [f32; 6]) -> Result<(), DrawError>,
) -> Result<(), DrawError> {
    let mut glyphs = 0usize;
    for (item, space) in walk {
        if let DisplayItem::Text(run) = item {
            glyphs += run.glyphs.len();
            if Text::page_bytes(glyphs) > INSTANCE_BYTES {
                return Err(DrawError::Budget("glyph instances"));
            }
            visit(&list.fonts[run.font.0 as usize], run, space.0)?;
        }
    }
    Ok(())
}

/// Exact startup strikes of available faces, capped at the size of the upload
/// set. The disk cache also matches each strike's file digest and face index.
pub fn page_strikes(
    list: &DisplayList,
    scale: f32,
    rasterizer: &mut dyn PageRasterizer,
) -> Result<Vec<xiu_glyphs::Strike>, DrawError> {
    check_list(list)?;
    if !scale.is_finite() || scale <= 0. {
        return Err(DrawError::InvalidScale);
    }
    let root = Affine::root(scale, [0.; 2], [0; 2]);
    let mut strikes = Vec::new();
    let all = Walk::new(list, None, root, [0.; 2], Bounds::default());
    visit_runs(list, all, |face, run, transform| {
        if strikes.len() < xiu_glyphs::disk::PRELOAD_GLYPHS && !run.glyphs.is_empty() {
            let strike = page_text::page_strike(face, run, transform, scale);
            let size = f32::from_bits(strike.pixel_size_bits);
            if size.is_finite()
                && size > 0.
                && !strikes.contains(&strike)
                && page_text::resolve_face(rasterizer, face).1.is_some()
            {
                strikes.push(strike);
            }
        }
        Ok(())
    })?;
    Ok(strikes)
}

/// A tight integer scissor plus a persistent chain of analytic clips in device space.
/// Transform pops never change the shapes already stored in this chain.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Clip {
    pub scissor: Bounds,
    pub mask: Option<usize>,
}
pub(super) struct Mask {
    pub shape: Shape,
    pub parent: Option<usize>,
    /// Nothing reads the mask outside of these pixels, not even a mask inside it.
    pub needed: Bounds,
    /// What is painted with this very mask is in these pixels.
    pub ink: Bounds,
}

/// Paints one after the other that a single render pass can hold.
pub(super) struct Batch {
    /// The operation after the last of them.
    pub end: usize,
    /// Their masks. If there are several, their ink does not overlap, so one texture holds them all.
    pub masks: Vec<usize>,
}

impl Batch {
    /// A mask inside so many others is alone in its batch, since `MaskCache` can then go on from the
    /// ones around it.
    const DEPTH: usize = 4;
    /// Each new one is compared with all before it.
    const MOST: usize = 256;

    pub fn new(ops: &[Op], masks: &[Mask], start: usize) -> Self {
        let mut batch = Self {
            end: start,
            masks: Vec::new(),
        };
        let mut deep = false;
        while let Some(Op::Paint(clip, _)) = ops.get(batch.end) {
            if let Some(id) = clip.mask
                && !batch.masks.iter().rev().any(|&other| other == id)
            {
                let ink = masks[id].ink;
                let ends = deep
                    || batch.masks.len() == Self::MOST
                    || batch
                        .masks
                        .iter()
                        .any(|&other| !masks[other].ink.intersection(ink).is_empty());
                deep = chain(masks, id).nth(Self::DEPTH).is_some();
                if ends || (deep && !batch.masks.is_empty()) {
                    break;
                }
                batch.masks.push(id);
            }
            batch.end += 1;
        }
        batch
    }
}

/// A mask and those around it, outwards.
fn chain(masks: &[Mask], id: usize) -> impl Iterator<Item = usize> {
    std::iter::successors(Some(id), |&id| masks[id].parent)
}

/// One mask that a pass draws.
pub(super) struct Step {
    pub node: usize,
    /// It is cut by the one around it, which is in the other texture.
    pub inside: bool,
    pub scissor: Bounds,
}

/// Two scratch textures hold the last two intersections. On a push (and often
/// on a pop) continue from a resident ancestor. Replay from the root only when
/// both scratch textures have been reused. Budgeting follows the same schedule.
#[derive(Default)]
pub(super) struct MaskCache {
    slots: [Option<usize>; 2],
    chain: Vec<usize>,
    /// Several masks that are side by side in one texture, and which one. The slots are then empty.
    beside: (Vec<usize>, usize),
}

impl MaskCache {
    /// Calls `draw` for each pass, with the texture it draws in. Returns the one with the masks.
    pub fn visit(
        &mut self,
        nodes: &[Mask],
        masks: &[usize],
        mut draw: impl FnMut(usize, &[Step]),
    ) -> usize {
        if masks.iter().all(|id| self.beside.0.contains(id)) {
            return self.beside.1;
        }
        self.beside.0.clear();
        if let [id] = masks {
            return self.visit_one(nodes, *id, draw);
        }
        self.slots = [None; 2];
        let depth = |id| chain(nodes, id).count();
        let most = masks.iter().map(|&id| depth(id)).max().unwrap_or(0);
        // All of them are complete after the last pass, so those with less around them start later.
        for left in (0..most).rev() {
            let steps: Vec<_> = masks
                .iter()
                .filter_map(|&id| {
                    let node = chain(nodes, id).nth(left)?;
                    Some(Step {
                        node,
                        inside: nodes[node].parent.is_some(),
                        scissor: nodes[id].ink,
                    })
                })
                .collect();
            draw(left % 2, &steps);
        }
        self.beside = (masks.to_vec(), 0);
        0
    }

    fn visit_one(
        &mut self,
        nodes: &[Mask],
        id: usize,
        mut draw: impl FnMut(usize, &[Step]),
    ) -> usize {
        self.chain.clear();
        let mut node = Some(id);
        let mut input = None;
        while let Some(i) = node {
            if let Some(slot) = self.slots.iter().position(|&v| v == Some(i)) {
                input = Some(slot);
                break;
            }
            self.chain.push(i);
            node = nodes[i].parent;
        }
        for &i in self.chain.iter().rev() {
            let output = input.map_or(0, |slot| 1 - slot);
            let step = Step {
                node: i,
                inside: input.is_some(),
                scissor: nodes[i].needed,
            };
            draw(output, &[step]);
            self.slots[output] = Some(i);
            input = Some(output);
        }
        input.unwrap()
    }
}
pub(super) enum Primitive {
    Shape(Box<Shape>, Option<ImageIndex>),
    Glyphs(Vec<PageQuad>),
}
impl Primitive {
    fn shape(shape: Shape, image: Option<ImageIndex>, clip: Clip) -> (Self, Bounds) {
        let bounds = shape.bounds(clip.scissor);
        (Self::Shape(Box::new(shape), image), bounds)
    }
}
/// The polygon that cuts a finished layer, in device pixels.
pub(super) struct Cut {
    points: Vec<[f64; 2]>,
    rule: FillRule,
}

impl Cut {
    fn new(space: Affine, points: &[Point], rule: FillRule) -> Self {
        let points = points
            .iter()
            .map(|p| space.point(p.x, p.y).map(f64::from))
            .collect();
        Self { points, rule }
    }

    /// The pixels it can cover. The conversion of a number that is too large or none stops at the
    /// ends of the range.
    fn bounds(&self) -> Bounds {
        let edge = |axis: usize, pick: fn(f64, f64) -> f64, none| {
            self.points.iter().map(|p| p[axis]).fold(none, pick)
        };
        let low = |axis| edge(axis, f64::min, f64::INFINITY).floor() as u32;
        let high = |axis| edge(axis, f64::max, f64::NEG_INFINITY).ceil() as u32;
        let (x, y) = (low(0), low(1));
        Bounds {
            x,
            y,
            w: high(0).saturating_sub(x),
            h: high(1).saturating_sub(y),
        }
    }

    /// How much of each pixel in `bounds` it covers, row after row.
    pub fn coverage(&self, bounds: Bounds) -> Vec<u8> {
        let corner = [f64::from(bounds.x), f64::from(bounds.y)];
        let points: Vec<_> = self
            .points
            .iter()
            .map(|p| [p[0] - corner[0], p[1] - corner[1]])
            .collect();
        polygon_coverage(&points, self.rule, bounds.w, bounds.h)
    }

    /// What finding the coverage costs: each pixel once, and in each row 16 lines that can meet
    /// every side.
    fn work(&self, bounds: Bounds) -> u64 {
        u64::from(bounds.h) * (u64::from(bounds.w) + 16 * self.points.len() as u64)
    }
}

pub(super) enum Op {
    Paint(Clip, Primitive),
    Begin {
        bounds: Bounds,
        opacity: f32,
        cut: Option<Cut>,
        end: usize,
        slot: usize,
    },
    End(usize),
}

pub(super) struct Frame {
    pub ops: Vec<Op>,
    pub masks: Vec<Mask>,
    pub images: HashMap<ImageIndex, Image>,
    pub layer_sizes: Vec<[u32; 2]>,
    pub report: DrawReport,
}
pub(super) enum Image {
    Ready(wgpu::TextureView),
    Missing,
    Limited,
}

impl Frame {
    #[allow(clippy::too_many_arguments)]
    pub fn prepare(
        drawer: &mut Drawer,
        list: &DisplayList,
        walk: Walk<'_>,
        cache: &mut GlyphCache,
        rasterizer: &mut dyn PageRasterizer,
        source: &mut dyn ImageSource,
        viewport: Bounds,
        underlay: Option<Color>,
        mut pinned: VecDeque<PinnedRun>,
    ) -> Result<Self, DrawError> {
        let mut frame = Self {
            ops: Vec::new(),
            masks: Vec::new(),
            images: HashMap::new(),
            layer_sizes: Vec::new(),
            report: DrawReport::default(),
        };
        let mut clips = vec![Clip {
            scissor: viewport,
            mask: None,
        }];
        let mut layers: Vec<usize> = Vec::new();
        let mut contexts = Vec::new();
        let mut image_bytes = 0;
        let mut glyph_stats = GlyphStats::default();
        if let Some(color) = underlay {
            let shape = Shape::underlay(viewport, color);
            frame
                .ops
                .push(Op::Paint(clips[0], Primitive::Shape(Box::new(shape), None)));
        }
        if list.background.a > 0 {
            let shape = Shape::rect(Affine::IDENTITY, viewport.rect(), list.background, None);
            frame
                .ops
                .push(Op::Paint(clips[0], Primitive::Shape(Box::new(shape), None)));
        }
        for (item, t) in walk {
            let clip = *clips.last().unwrap();
            // New display-list variants must compile under the engine's Cargo patch.
            #[allow(unreachable_patterns)]
            let (primitive, bounds) = match item {
                DisplayItem::Rect { rect, color, radii } => {
                    let shape = Shape::rect(t, *rect, *color, *radii);
                    Primitive::shape(shape, None, clip)
                }
                DisplayItem::Border {
                    rect,
                    widths,
                    styles,
                    colors,
                    radii,
                } => {
                    let (shape, count) = Shape::border(t, *rect, *widths, *styles, *colors, *radii);
                    frame.report.skipped.border_style_solid += count;
                    Primitive::shape(shape, None, clip)
                }
                DisplayItem::Image {
                    image,
                    rect,
                    rendering,
                } => {
                    let start = Instant::now();
                    let img = frame.images.entry(*image).or_insert_with(|| {
                        let name = source.name(*image);
                        let there = source.uploaded(*image).cloned();
                        if let Some(view) =
                            there.or_else(|| name.and_then(|name| drawer.pictures.get(name)))
                        {
                            let bytes = texture_bytes(view.texture());
                            if bytes > IMAGE_BYTES - image_bytes {
                                return Image::Limited;
                            }
                            image_bytes += bytes;
                            return Image::Ready(view);
                        }
                        let img = upload_image(drawer, source.image(*image), &mut image_bytes);
                        if let (Image::Ready(view), Some(name)) = (&img, name) {
                            drawer.pictures.keep(name, view);
                        }
                        img
                    });
                    frame.report.spent.pictures += start.elapsed();
                    match img {
                        Image::Ready(_) => {
                            Primitive::shape(Shape::image(t, *rect, *rendering), Some(*image), clip)
                        }
                        Image::Missing => {
                            frame.report.skipped.missing_image += 1;
                            continue;
                        }
                        Image::Limited => {
                            frame.report.skipped.image_limit += 1;
                            continue;
                        }
                    }
                }
                DisplayItem::Text(run) => {
                    let quads = page_text::prepare_run(
                        pinned.pop_front().unwrap(),
                        cache,
                        &drawer.device,
                        rasterizer,
                        &list.fonts[run.font.0 as usize],
                        &mut glyph_stats,
                    )?;
                    let bounds = quads.iter().fold(Bounds::default(), |b, q| {
                        b.union(Bounds::quad(q.bounds(), clip.scissor))
                    });
                    (Primitive::Glyphs(quads), bounds)
                }
                DisplayItem::PushClip { .. } | DisplayItem::PushScrollFrame { .. } => {
                    // The engine wrote what is in a scroll frame at the frame's own position.
                    let (rect, radii) = match item {
                        DisplayItem::PushClip { rect, radii } => (rect, *radii),
                        DisplayItem::PushScrollFrame { clip, .. } => (clip, None),
                        _ => unreachable!(),
                    };
                    let shape = Shape::clip(t, *rect, radii).within(viewport);
                    let scissor = shape.bounds(clip.scissor);
                    let mask = if scissor.is_empty() || shape.scissor_clip() {
                        clip.mask
                    } else {
                        let id = frame.masks.len();
                        frame.masks.push(Mask {
                            shape,
                            parent: clip.mask,
                            needed: Bounds::default(),
                            ink: Bounds::default(),
                        });
                        Some(id)
                    };
                    clips.push(Clip { scissor, mask });
                    continue;
                }
                DisplayItem::PopClip | DisplayItem::PopScrollFrame => {
                    clips.pop();
                    continue;
                }
                DisplayItem::PushStackingContext { opacity, .. } => {
                    contexts.push(*opacity < 1.);
                    if *opacity < 1. {
                        layers.push(frame.begin_layer(*opacity, None));
                    }
                    continue;
                }
                // The polygon cuts the finished group, so an edge that several items share is
                // blended once. The clips around the group are in the clips of its items.
                DisplayItem::PushPolygonClip { points, rule, .. } => {
                    layers.push(frame.begin_layer(1., Some(Cut::new(t, points, *rule))));
                    continue;
                }
                DisplayItem::PopStackingContext | DisplayItem::PopPolygonClip => {
                    if matches!(item, DisplayItem::PopPolygonClip) || contexts.pop().unwrap() {
                        let begin = layers.pop().unwrap();
                        let end_index = frame.ops.len();
                        let Op::Begin {
                            end,
                            bounds,
                            cut,
                            opacity,
                            ..
                        } = &mut frame.ops[begin]
                        else {
                            unreachable!()
                        };
                        *end = end_index;
                        if *opacity <= 0. {
                            // Nobody sees it, so there is nothing to draw.
                            *bounds = Bounds::default();
                        }
                        if let Some(cut) = cut {
                            *bounds = bounds.intersection(cut.bounds());
                        }
                        let bounds = *bounds;
                        frame.extend_layer(layers.last(), bounds);
                        frame.ops.push(Op::End(begin));
                    }
                    continue;
                }
                // Leaving an item out would draw the page wrong.
                _ => return Err(DrawError::UnknownItem),
            };
            if bounds.is_empty() {
                continue;
            }
            frame.extend_layer(layers.last(), bounds);
            let whole = match &primitive {
                Primitive::Shape(shape, _) => shape.bounds(viewport),
                Primitive::Glyphs(quads) => quads.iter().fold(Bounds::default(), |b, q| {
                    b.union(Bounds::quad(q.bounds(), viewport))
                }),
            };
            let stays = match &primitive {
                Primitive::Shape(shape, _) => shape.stays_in_bounds(),
                Primitive::Glyphs(_) => true,
            };
            let clip = if drawer.plain() {
                Clip {
                    mask: frame.mask_for(clip.mask, viewport),
                    ..clip
                }
            } else if !stays {
                Clip {
                    mask: frame.mask_for(clip.mask, clip.scissor),
                    ..clip
                }
            } else {
                Clip {
                    // Items that no edge cuts can be drawn together, whatever clips are around them.
                    scissor: if whole == bounds {
                        viewport
                    } else {
                        clip.scissor
                    },
                    mask: frame.mask_for(clip.mask, bounds),
                }
            };
            match (frame.ops.last_mut(), primitive) {
                (
                    Some(Op::Paint(previous_clip, Primitive::Glyphs(previous))),
                    Primitive::Glyphs(mut quads),
                ) if *previous_clip == clip => previous.append(&mut quads),
                (_, primitive) => frame.ops.push(Op::Paint(clip, primitive)),
            }
        }
        frame.report.atlas_misses = glyph_stats.atlas_misses;
        frame.report.skipped.missing_face = glyph_stats.missing_face;
        frame.report.skipped.atlas_full = glyph_stats.atlas_full;
        frame.report.skipped.glyph_too_large = glyph_stats.glyph_too_large;
        Ok(frame)
    }

    /// The mask of the clips that change something in `ink`. It is drawn there, with those around it.
    /// One that is not needed is taken all the same if the item before has it: to change costs more.
    fn mask_for(&mut self, mut mask: Option<usize>, ink: Bounds) -> Option<usize> {
        let before = match self.ops.last() {
            Some(Op::Paint(clip, _)) => clip.mask,
            _ => None,
        };
        while let Some(id) = mask
            && mask != before
            && self.masks[id].shape.spares(ink)
        {
            mask = self.masks[id].parent;
        }
        if let Some(id) = mask {
            self.masks[id].ink = self.masks[id].ink.union(ink);
        }
        let mut node = mask;
        while let Some(id) = node {
            let mask = &mut self.masks[id];
            mask.needed = mask.needed.union(ink);
            node = mask.parent;
        }
        mask
    }

    /// Where the layer starts in the commands. Its bounds and its end are known when it is popped.
    fn begin_layer(&mut self, opacity: f32, cut: Option<Cut>) -> usize {
        self.ops.push(Op::Begin {
            bounds: Bounds::default(),
            opacity,
            cut,
            end: 0,
            slot: 0,
        });
        self.ops.len() - 1
    }

    fn extend_layer(&mut self, layer: Option<&usize>, child: Bounds) {
        if let Some(&i) = layer {
            let Op::Begin { bounds, .. } = &mut self.ops[i] else {
                unreachable!()
            };
            *bounds = bounds.union(child);
        }
    }

    /// Gives each layer a surface. Those of the same depth follow one another, so they can share one that holds the
    /// largest. Or else only layers of the same size share one. Whether the surfaces are within the limit.
    fn assign_surfaces(&mut self, viewport: Bounds, by_depth: bool) -> bool {
        self.layer_sizes.clear();
        let mut free: HashMap<[u32; 2], Vec<usize>> = HashMap::new();
        let mut depth = 0;
        let mut i = 0;
        while i < self.ops.len() {
            match &mut self.ops[i] {
                Op::Paint(..) => {}
                Op::Begin {
                    bounds, slot, end, ..
                } => {
                    let bounds = bounds.intersection(viewport);
                    if bounds.is_empty() {
                        i = *end + 1;
                        continue;
                    }
                    let there = if by_depth {
                        (depth < self.layer_sizes.len()).then_some(depth)
                    } else {
                        free.get_mut(&[bounds.w, bounds.h]).and_then(Vec::pop)
                    };
                    *slot = there.unwrap_or_else(|| {
                        self.layer_sizes.push([0; 2]);
                        self.layer_sizes.len() - 1
                    });
                    let [w, h] = &mut self.layer_sizes[*slot];
                    (*w, *h) = (bounds.w.max(*w), bounds.h.max(*h));
                    depth += 1;
                }
                &mut Op::End(begin) => {
                    depth -= 1;
                    if let Op::Begin { slot, .. } = self.ops[begin] {
                        free.entry(self.layer_sizes[slot]).or_default().push(slot);
                    }
                }
            }
            i += 1;
        }
        layer_bytes(&self.layer_sizes) <= LAYER_BYTES
    }

    /// All reservation and limit checks finish before we record the first pass into the caller's encoder.
    pub(super) fn budget(&mut self, viewport: Bounds) -> Result<(), DrawError> {
        let mut cut_work = 0u64;
        let mut command_bytes = 0usize;
        let mut glyph_bytes = 0usize;
        let mut cached = MaskCache::default();
        let mut i = 0;
        let mut batched = 0;
        while i < self.ops.len() {
            if i >= batched && matches!(self.ops[i], Op::Paint(..)) {
                let batch = Batch::new(&self.ops, &self.masks, i);
                batched = batch.end;
                if !batch.masks.is_empty() {
                    cached.visit(&self.masks, &batch.masks, |_, steps| {
                        command_bytes += steps.len() * COMMAND_BYTES;
                    });
                }
            }
            match &mut self.ops[i] {
                Op::Paint(_, primitive) => match primitive {
                    Primitive::Shape(..) => command_bytes += COMMAND_BYTES,
                    Primitive::Glyphs(q) => glyph_bytes += Text::page_bytes(q.len()),
                },
                Op::Begin {
                    bounds, end, cut, ..
                } => {
                    let bounds = bounds.intersection(viewport);
                    if bounds.is_empty() {
                        i = *end + 1;
                        continue;
                    }
                    cut_work += cut.as_ref().map_or(0, |cut| cut.work(bounds));
                    if cut_work > CUT_WORK {
                        return Err(DrawError::Budget("polygon clips"));
                    }
                    command_bytes += COMMAND_BYTES;
                }
                Op::End(_) => {}
            }
            i += 1;
            if command_bytes.next_multiple_of(CHUNK_BYTES) + glyph_bytes > INSTANCE_BYTES {
                return Err(DrawError::Budget("draw data"));
            }
        }
        if !self.assign_surfaces(viewport, true) {
            // A wide layer and a high one of the same depth would share a surface as wide and as high as both.
            return match self.assign_surfaces(viewport, false) {
                true => Ok(()),
                false => Err(DrawError::Budget("opacity textures")),
            };
        }
        // A step of the wheel changes the sizes a little. In larger steps the next frame can have the same surfaces.
        const STEP: u32 = 256;
        let rounded: Vec<_> = self
            .layer_sizes
            .iter()
            .map(|&[w, h]| {
                [(w, viewport.w), (h, viewport.h)]
                    .map(|(side, most)| side.next_multiple_of(STEP).min(most))
            })
            .collect();
        if layer_bytes(&rounded) <= LAYER_BYTES {
            self.layer_sizes = rounded;
        }
        Ok(())
    }
}

fn layer_bytes(sizes: &[[u32; 2]]) -> u64 {
    let of = |&[w, h]: &[u32; 2]| 4 * u64::from(w) * u64::from(h);
    sizes.iter().map(of).sum()
}

impl Drawer {
    /// Consume a frame's generated images. Only device textures survive the upload.
    pub fn upload_pictures(
        &self,
        pictures: Vec<lhtml_display_list::Picture>,
    ) -> Result<Vec<wgpu::TextureView>, DrawError> {
        let mut used = 0;
        pictures
            .into_iter()
            .map(|picture| {
                let image = Rgba8Image {
                    width: picture.width,
                    height: picture.height,
                    pixels: picture.pixels,
                };
                match upload_image(self, Some(image), &mut used) {
                    Image::Ready(view) => Ok(view),
                    _ => Err(DrawError::Budget("generated images")),
                }
            })
            .collect()
    }
}

fn upload_image(drawer: &Drawer, data: Option<Rgba8Image>, used: &mut u64) -> Image {
    let Some(Rgba8Image {
        width,
        height,
        mut pixels,
    }) = data
    else {
        return Image::Missing;
    };
    let max = drawer.device.limits().max_texture_dimension_2d;
    if width == 0 || height == 0 || width.max(height) > max {
        return Image::Limited;
    }
    let bytes = u64::from(width) * u64::from(height) * 4;
    if bytes > IMAGE_BYTES - *used || bytes != pixels.len() as u64 {
        return Image::Limited;
    }
    for pixel in pixels.as_chunks_mut::<4>().0 {
        let alpha = u16::from(pixel[3]);
        for c in &mut pixel[..3] {
            *c = ((u16::from(*c) * alpha + 127) / 255) as u8
        }
    }
    let tex = texture(
        &drawer.device,
        "decoded page image",
        [width, height],
        PAGE_FORMAT,
        wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
    );
    drawer.queue.write_texture(
        tex.as_image_copy(),
        &pixels,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width * 4),
            rows_per_image: Some(height),
        },
        tex.size(),
    );
    *used += bytes;
    Image::Ready(tex.create_view(&Default::default()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decoded_image_budget_is_cumulative_and_memoizes_rejections() {
        use lhtml_display_list::{ImageDescriptor, Rect, Size};

        let Some(gpu) = crate::headless_device() else {
            return;
        };
        // One red pixel, then 64 MiB of transparent pixels. Split the latter
        // on small devices so only the byte cap can reject the last image.
        let max = gpu.device.limits().max_texture_dimension_2d;
        let tile: u32 = if max >= 4096 { 4096 } else { 2048 };
        assert!(tile <= max);
        let mut list = DisplayList::new(Size {
            width: 1.,
            height: 1.,
        });
        for index in 0..=(4096 / tile).pow(2) {
            let side = if index == 0 { 1 } else { tile };
            list.images.push(ImageDescriptor {
                url: format!("image-{index}"),
                media_type: None,
                width: side,
                height: side,
                fingerprint: None,
            });
            let image = DisplayItem::Image {
                image: ImageIndex(index),
                rect: Rect::new(0., 0., 1., 1.),
                rendering: Default::default(),
            };
            list.items.extend([image.clone(), image]);
        }
        let mut drawer = Drawer::new(&gpu.device, &gpu.queue);
        let mut cache = GlyphCache::for_renderer(&gpu.device, &gpu.queue);
        let mut calls = vec![0; list.images.len()];
        let (image, report) = drawer
            .render_offscreen(&list, 1., &mut cache, &mut (), &mut |index: ImageIndex| {
                calls[index.0 as usize] += 1;
                let side = list.images[index.0 as usize].width;
                Some(Rgba8Image {
                    width: side,
                    height: side,
                    pixels: if index.0 == 0 {
                        vec![255, 0, 0, 255]
                    } else {
                        vec![0; 4 * side.pow(2) as usize]
                    },
                })
            })
            .unwrap();
        assert_eq!(calls, vec![1; list.images.len()]);
        assert_eq!(report.skipped.image_limit, 2);
        assert_eq!(image.pixels, [255, 0, 0, 255]);
    }

    /// What was uploaded before takes memory as well: without counting it a frame could hold
    /// twice the limit.
    #[test]
    fn images_uploaded_before_count_against_the_frames_budget() {
        use lhtml_display_list::{ImageDescriptor, Picture, Rect, Size};

        struct Source(wgpu::TextureView, u32);
        impl ImageSource for Source {
            fn uploaded(&self, index: ImageIndex) -> Option<&wgpu::TextureView> {
                (index.0 < self.1).then_some(&self.0)
            }
            fn image(&mut self, _: ImageIndex) -> Option<Rgba8Image> {
                Some(Rgba8Image {
                    width: 1,
                    height: 1,
                    pixels: vec![255, 0, 0, 255],
                })
            }
        }

        let Some(gpu) = crate::headless_device() else {
            return;
        };
        let mut drawer = Drawer::new(&gpu.device, &gpu.queue);
        let mut cache = GlyphCache::for_renderer(&gpu.device, &gpu.queue);
        const SIDE: u32 = 2048;
        let clear = Picture {
            width: SIDE,
            height: SIDE,
            pixels: vec![0; 4 * SIDE.pow(2) as usize],
        };
        let view = drawer.upload_pictures(vec![clear]).unwrap().remove(0);
        // Four of them are the whole budget, so a red pixel behind them has no room.
        for (uploaded, limited, pixel) in
            [(3, 0, [255, 0, 0, 255]), (4, 1, [255; 4]), (5, 2, [255; 4])]
        {
            let mut list = DisplayList::new(Size {
                width: 1.,
                height: 1.,
            });
            for index in 0..=uploaded {
                let side = if index == uploaded { 1 } else { SIDE };
                list.images.push(ImageDescriptor {
                    url: format!("image-{index}"),
                    media_type: None,
                    width: side,
                    height: side,
                    fingerprint: None,
                });
                list.items.push(DisplayItem::Image {
                    image: ImageIndex(index),
                    rect: Rect::new(0., 0., 1., 1.),
                    rendering: Default::default(),
                });
            }
            let mut source = Source(view.clone(), uploaded);
            let (image, report) = drawer
                .render_offscreen(&list, 1., &mut cache, &mut (), &mut source)
                .unwrap();
            assert_eq!(report.skipped.image_limit, limited, "{uploaded}");
            assert_eq!(image.pixels, pixel, "{uploaded}");
        }
    }

    #[test]
    fn pin_limits_glyph_instances_across_valid_runs() {
        use lhtml_display_list::{FontIndex, Glyph, MAX_RUN_GLYPHS, TextRun};

        let Some(gpu) = crate::headless_device() else {
            return;
        };
        let mut list =
            DisplayList::from_bytes(include_bytes!("../../tests/fixtures/hello.lhdl")).unwrap();
        // A single run cannot reach 16 MiB. Spaces exercise the pinning limit
        // without wasting atlas space or producing quads for the later check.
        let space = Glyph {
            id: ' ' as u32,
            x: 0.,
            y: 0.,
        };
        let run = DisplayItem::Text(TextRun {
            font: FontIndex(0),
            size: 12.,
            color: Color::BLACK,
            origin: Default::default(),
            glyphs: vec![space; MAX_RUN_GLYPHS],
            text: " ".into(),
            clusters: vec![0; MAX_RUN_GLYPHS],
        });
        list.items = vec![run; 5];
        list.validate().unwrap();
        let mut cache = GlyphCache::for_renderer(&gpu.device, &gpu.queue);
        cache.begin_frame();
        let mut check = |list: &DisplayList| {
            pin(
                &gpu.device,
                &mut cache,
                list,
                Walk::new(list, None, Affine::IDENTITY, [0.; 2], Bounds::full([1; 2])),
                &mut (),
                1.,
            )
        };
        assert!(matches!(
            check(&list),
            Err(DrawError::Budget("glyph instances"))
        ));
        list.items.pop();
        check(&list).unwrap();
    }

    #[test]
    fn a_fixed_box_starts_at_a_whole_pixel_however_far_the_page_is_scrolled() {
        let list = DisplayList::new(lhtml_display_list::Size {
            width: 10.,
            height: 10.,
        });
        let rect = Rect::new(0., 0., 5., 5.);
        for scroll in [0., 0.3, 777.7, 30_000.3, 123_456.7] {
            for scale in [1., 1.25, 1.5] {
                let origin = [0., scroll];
                let root = Affine::root(scale, origin, [0, 37]);
                let mut spaces = Spaces::new(&list, root, origin);
                assert!(spaces.enter(&DisplayItem::PushFixed { rect }));
                assert_eq!(spaces.now().0, [scale, 0., 0., scale, 0., 37.]);
                assert!(spaces.enter(&DisplayItem::PopFixed));
                assert_eq!(spaces.now().0, root.0);
            }
        }
    }

    fn empty_frame() -> Frame {
        Frame {
            ops: vec![],
            masks: vec![],
            images: HashMap::new(),
            layer_sizes: vec![],
            report: DrawReport::default(),
        }
    }

    #[test]
    fn glyph_instances_share_the_draw_budget_with_whole_command_chunks() {
        let clip = Clip {
            scissor: Bounds::full([1; 2]),
            mask: None,
        };
        // Leave half a command chunk free. A single command costs a full chunk.
        let stride = Text::page_bytes(1) - Text::page_bytes(0);
        let count = ((16 << 20) - CHUNK_BYTES / 2) / stride;
        let quads = (0..count)
            .map(|_| PageQuad {
                origin: [0.; 2],
                matrix: [1., 0., 0., 1.],
                tint: [1.; 4],
                placement: xiu_glyphs::Placement {
                    kind: Kind::Mask,
                    page: 0,
                    origin: [0; 2],
                    size: [1; 2],
                    left: 0,
                    top: 0,
                },
            })
            .collect();
        let mut frame = empty_frame();
        frame.ops.push(Op::Paint(clip, Primitive::Glyphs(quads)));
        frame.budget(Bounds::full([8192, 4096])).unwrap();
        let shape = Shape::underlay(clip.scissor, Color::WHITE);
        frame
            .ops
            .push(Op::Paint(clip, Primitive::Shape(Box::new(shape), None)));
        assert!(matches!(
            frame.budget(Bounds::full([8192, 4096])),
            Err(DrawError::Budget("draw data"))
        ));
    }

    #[test]
    fn layer_reservations_reuse_siblings_and_bound_nested_surfaces() {
        let begin = || Op::Begin {
            bounds: Bounds::full([8192, 4096]),
            opacity: 0.5,
            cut: None,
            end: 0,
            slot: 0,
        };
        let mut frame = empty_frame();
        frame.ops = vec![begin(), Op::End(0), begin(), Op::End(2)];
        frame.budget(Bounds::full([8192, 4096])).unwrap();
        assert_eq!(frame.layer_sizes, [[8192, 4096]]);
        frame.layer_sizes.clear();
        frame.ops = vec![
            begin(),
            begin(),
            begin(),
            Op::End(2),
            Op::End(1),
            Op::End(0),
        ];
        assert!(matches!(
            frame.budget(Bounds::full([8192, 4096])),
            Err(DrawError::Budget("opacity textures"))
        ));
    }

    /// Three surfaces that are as wide as one layer and as high as the other are more than a frame may have. The layers
    /// themselves are small, and the page must not go away for them.
    #[test]
    fn wide_and_high_layers_side_by_side_do_not_need_a_surface_for_both() {
        let mut frame = empty_frame();
        for size in [[8192, 100], [100, 4096]] {
            let start = frame.ops.len();
            for _ in 0..3 {
                frame.begin_layer(0.5, None);
                let Some(Op::Begin { bounds, .. }) = frame.ops.last_mut() else {
                    unreachable!()
                };
                *bounds = Bounds::full(size);
            }
            frame.ops.extend((start..start + 3).rev().map(Op::End));
        }
        frame.budget(Bounds::full([8192, 4096])).unwrap();
        assert_eq!(frame.layer_sizes.len(), 6);
        for op in &frame.ops {
            if let Op::Begin { bounds, slot, .. } = op {
                assert_eq!(frame.layer_sizes[*slot], [bounds.w, bounds.h]);
            }
        }
    }
}
