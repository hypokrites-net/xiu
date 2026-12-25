//! Deferred paint servers and filter operations. All surfaces are sized and
//! charged while planning, before any referenced subtree is rasterized.
use super::*;

pub(super) struct Tile {
    plan: Plan,
    frame: IntRect,
    ts: Transform,
    alpha: f32,
}
impl Tile {
    pub fn peak(&self) -> u64 {
        // Include a packed clip buffer for the tile's direct children.
        2 * area(self.frame) + self.plan.peak_layer_pixels
    }
    pub fn render(self) -> Result<(Pixmap, Transform, f32)> {
        let mut map = Pixmap::new(self.frame.width(), self.frame.height()).ok_or_else(|| unsupported("tile"))?;
        self.plan.draw(&mut map, self.frame)?;
        Ok((map, self.ts, self.alpha))
    }
}

enum Op {
    Blur(usize, usize, usize),
    Merge(Vec<usize>),
}
pub(super) struct Filter {
    region: IntRect,
    ops: Vec<Op>,
}

impl Renderer<'_> {
    pub(super) fn tile(
        &mut self,
        id: NodeId,
        ctx: Context,
        path: &Path,
        context_box: Option<Option<(Rect, Transform)>>,
        alpha: f32,
        depth: usize,
    ) -> Result<Option<Tile>> {
        if self.patterns.contains(&id) {
            return Ok(None);
        }
        if self.patterns.len() >= 8 {
            return Err(unsupported("pattern-depth"));
        }
        let doc = &self.scene.doc;
        let e = doc.element(id).unwrap();
        self.attributes(e)?;
        let (w, h, x, y) = match e.attr("patternUnits").unwrap_or("objectBoundingBox") {
            "userSpaceOnUse" => (
                coord(e, "width", ctx.size[0])?,
                coord(e, "height", ctx.size[1])?,
                0.,
                0.,
            ),
            "objectBoundingBox" => {
                // A context paint tiles over the context shape's box, here as
                // its local-space bounds (exact unless the mapping rotates).
                let b = match context_box {
                    Some(c) => c.and_then(|(b, ts)| b.transform(ts)),
                    None => path.compute_tight_bounds(),
                };
                let Some(b) = b else {
                    return Ok(None);
                };
                (
                    coord(e, "width", 1.)? * b.width(),
                    coord(e, "height", 1.)? * b.height(),
                    b.x(),
                    b.y(),
                )
            }
            _ => return Err(unsupported("patternUnits")),
        };
        if w <= 0. || h <= 0. {
            return Ok(None);
        }
        let own = match e.attr("patternTransform") {
            Some(t) => transform(t)?,
            None => Transform::identity(),
        };
        let raster = |(sx, sy): (f32, f32)| {
            let (width, height) = ((w * sx).ceil() as u32, (h * sy).ceil() as u32);
            let fits = width.max(height) <= 4096 && u64::from(width) * u64::from(height) <= 4 * 1024 * 1024;
            fits.then_some((width, height))
        };
        // a tile its own transform makes too large is drawn smaller and scaled up
        let (width, height) = raster(ctx.ts.pre_concat(own).get_scale())
            .or_else(|| raster(ctx.ts.get_scale()))
            .ok_or_else(|| unsupported("tile-limit"))?;
        let Some(frame) = IntRect::from_xywh(0, 0, width, height) else {
            return Ok(None);
        };
        self.charge(frame, 0, 1)?;
        let mut plan = Plan::default();
        let mut content = Context::new(ctx.size);
        content.ts = Transform::from_scale(width as f32 / w, height as f32 / h).pre_translate(-x, -y);
        let to_user = content.ts.invert().map(|t| own.pre_concat(t));
        let Some(ts) = to_user.filter(|t| t.is_valid()) else {
            return Ok(None);
        };
        self.patterns.push(id);
        for child in doc.children(id) {
            self.plan(child, &mut plan, content, frame.to_rect(), depth + 1, None)?;
        }
        self.patterns.pop();
        let tile = Tile { plan, frame, ts, alpha };
        if tile.peak() > 32 * 1024 * 1024 {
            return Err(unsupported("layer-limit"));
        }
        Ok(Some(tile))
    }

    pub(super) fn region(&mut self, id: NodeId, ctx: Context, b: Rect, clip: Rect) -> Result<Option<IntRect>> {
        let e = self.scene.doc.element(id).unwrap();
        self.attributes(e)?;
        let (size, ts) = match e.attr("filterUnits").unwrap_or("objectBoundingBox") {
            "userSpaceOnUse" => (ctx.size, ctx.ts),
            "objectBoundingBox" => (
                [1., 1.],
                Transform::from_translate(b.x(), b.y()).pre_scale(b.width(), b.height()),
            ),
            _ => return Err(unsupported("filterUnits")),
        };
        let dim = |key, default, axis: usize| length(e.attr(key).unwrap_or(default), size[axis]);
        Ok(Rect::from_xywh(
            dim("x", "-10%", 0)?,
            dim("y", "-10%", 1)?,
            dim("width", "120%", 0)?,
            dim("height", "120%", 1)?,
        )
        .and_then(|r| r.transform(ts))
        .and_then(|r| r.intersect(&clip))
        .and_then(pixel_bounds))
    }

    pub(super) fn filter(&mut self, id: NodeId, ctx: Context, b: IntRect, region: IntRect) -> Result<Filter> {
        if area(b) > 4 * 1024 * 1024 {
            return Err(unsupported("filter-limit"));
        }
        let doc = &self.scene.doc;
        let mut names = HashMap::new();
        let mut ops = Vec::new();
        for child in doc.children(id) {
            let Some(e) = doc.element(child) else { continue };
            if ops.len() >= 16 {
                return Err(unsupported("filter-limit"));
            }
            self.attributes(e)?;
            // Slot zero is the isolated source. Omitted inputs use the previous output.
            let input = |node: &Element| match node.attr("in") {
                Some("SourceGraphic") => 0,
                Some(name) => names.get(name).copied().unwrap_or(ops.len()),
                None => ops.len(),
            };
            let op = match e.name.local.as_str() {
                "feGaussianBlur" => {
                    let mut values = e
                        .attr("stdDeviation")
                        .unwrap_or("0")
                        .split(|c: char| c.is_ascii_whitespace() || c == ',')
                        .filter(|v| !v.is_empty())
                        .map(number);
                    let x = values.next().transpose()?.unwrap_or(0.);
                    let y = values.next().transpose()?.unwrap_or(x);
                    if values.next().is_some() || x < 0. || y < 0. {
                        return Err(unsupported("stdDeviation"));
                    }
                    let (sx, sy) = ctx.ts.get_scale();
                    // Match the variance of a box kernel to the requested deviation.
                    let radius = |v: f32| (v * 3f32.sqrt()).round().min(64.) as usize;
                    self.charge(b, 0, 6)?;
                    Op::Blur(input(e), radius(x * sx), radius(y * sy))
                }
                "feMerge" => {
                    let mut inputs = Vec::new();
                    for node in doc
                        .children(child)
                        .filter_map(|n| doc.element(n))
                        .filter(|n| n.name.local == "feMergeNode")
                    {
                        if inputs.len() >= 32 {
                            return Err(unsupported("merge-limit"));
                        }
                        self.attributes(node)?;
                        inputs.push(input(node));
                    }
                    self.charge(b, 0, inputs.len() + 2)?;
                    Op::Merge(inputs)
                }
                _ => return Err(unsupported(&e.name.local)),
            };
            ops.push(op);
            if let Some(name) = e.attr("result") {
                names.insert(name, ops.len());
            }
        }
        Ok(Filter { region, ops })
    }
}

impl Filter {
    pub fn extra(&self, b: IntRect) -> u64 {
        area(b) * (self.ops.len() as u64 + 1)
    }
    pub fn apply(self, source: Pixmap, b: IntRect) -> Pixmap {
        let mut slots = vec![source];
        let w = b.width() as usize;
        let h = b.height() as usize;
        for op in self.ops {
            let mut out = Pixmap::new(b.width(), b.height()).unwrap();
            match op {
                Op::Blur(i, x, y) => {
                    let mut tmp = Pixmap::new(b.width(), b.height()).unwrap();
                    blur(slots[i].data(), tmp.data_mut(), w, h, 1, w, x);
                    blur(tmp.data(), out.data_mut(), h, w, w, 1, y);
                }
                Op::Merge(inputs) => {
                    for i in inputs {
                        out.draw_pixmap(
                            0,
                            0,
                            slots[i].as_ref(),
                            &PixmapPaint::default(),
                            Transform::identity(),
                            None,
                        );
                    }
                }
            }
            // Keep the source available outside the region, clip each primitive's output.
            let r = self.region;
            for (row, data) in out.data_mut().chunks_exact_mut(w * 4).enumerate() {
                let y = b.y() + row as i32;
                if y < r.top() || y >= r.bottom() {
                    data.fill(0)
                } else {
                    data[..(r.left() - b.left()) as usize * 4].fill(0);
                    data[(r.right() - b.left()) as usize * 4..].fill(0);
                }
            }
            slots.push(out);
        }
        slots.pop().unwrap()
    }
}

// Sliding sums over premultiplied RGBA with transparent samples beyond the frame.
fn blur(src: &[u8], dst: &mut [u8], len: usize, lines: usize, step: usize, stride: usize, r: usize) {
    let divisor = (2 * r + 1) as u32;
    for line in 0..lines {
        for c in 0..4 {
            let at = |i: usize| 4 * (line * stride + i * step) + c;
            let mut sum: u32 = (0..r.min(len)).map(|i| src[at(i)] as u32).sum();
            for i in 0..len {
                if i + r < len {
                    sum += src[at(i + r)] as u32;
                }
                dst[at(i)] = ((sum + r as u32) / divisor) as u8;
                if i >= r {
                    sum -= src[at(i - r)] as u32;
                }
            }
        }
    }
}
