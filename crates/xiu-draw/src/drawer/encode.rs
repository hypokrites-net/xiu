use super::frame::{Batch, Frame, Image, Mask, MaskCache, Op, Primitive};
use super::*;
use crate::{
    geometry::{Commands, Paint, Shape},
    text::PageInstances,
};

struct Attachment<'a> {
    view: &'a wgpu::TextureView,
    format: wgpu::TextureFormat,
    bounds: Bounds,
    /// Its first pass clears it to this.
    clear: Option<wgpu::Color>,
}

impl Attachment<'_> {
    fn pass<'a>(&mut self, encoder: &'a mut wgpu::CommandEncoder) -> wgpu::RenderPass<'a> {
        let load = self
            .clear
            .take()
            .map_or(wgpu::LoadOp::Load, wgpu::LoadOp::Clear);
        pass(encoder, self.view, self.bounds, load)
    }
}

fn pass<'a>(
    encoder: &'a mut wgpu::CommandEncoder,
    view: &wgpu::TextureView,
    size: Bounds,
    load: wgpu::LoadOp<wgpu::Color>,
) -> wgpu::RenderPass<'a> {
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("page display list"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load,
                store: wgpu::StoreOp::Store,
            },
        })],
        ..Default::default()
    });
    // The surface of a layer can be larger than the layer.
    pass.set_viewport(0., 0., size.w as f32, size.h as f32, 0., 1.);
    pass
}

/// One of the last frame's, or a new one. What is in it is of no use to anybody.
fn surface(
    left: &mut Vec<wgpu::TextureView>,
    device: &wgpu::Device,
    size: [u32; 2],
    format: wgpu::TextureFormat,
) -> wgpu::TextureView {
    if let Some(i) = left.iter().position(|view| {
        let texture = view.texture();
        [texture.width(), texture.height()] == size && texture.format() == format
    }) {
        return left.swap_remove(i);
    }
    texture(
        device,
        "page intermediate",
        size,
        format,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
    )
    .create_view(&Default::default())
}

/// At most two R8 images, independent of nesting depth.
struct Masks {
    views: [wgpu::TextureView; 2],
    cached: MaskCache,
    last: usize,
    bounds: Bounds,
}

impl Masks {
    fn render(
        &mut self,
        masks: &[usize],
        nodes: &[Mask],
        drawer: &Drawer,
        encoder: &mut wgpu::CommandEncoder,
        commands: &mut Commands,
    ) -> usize {
        let mut passes = 0;
        self.last = self.cached.visit(nodes, masks, |out, steps| {
            let mut pass = pass(
                encoder,
                &self.views[out],
                self.bounds,
                wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
            );
            for step in steps {
                let s = step.scissor.intersection(self.bounds);
                if s.is_empty() {
                    continue;
                }
                let (x, y) = (s.x - self.bounds.x, s.y - self.bounds.y);
                pass.set_scissor_rect(x, y, s.w, s.h);
                drawer.geometry[&MASK_FORMAT].draw(
                    &drawer.device,
                    &drawer.queue,
                    commands,
                    &mut pass,
                    Paint {
                        shape: &nodes[step.node].shape,
                        target: self.bounds,
                        image: None,
                        // Clip nodes intersect this parent in the shader. Only the final
                        // paint multiplies premultiplied colour by the resulting mask.
                        mask: step.inside.then(|| (&self.views[1 - out], self.bounds)),
                    },
                );
                commands.flush(&mut pass);
            }
            passes += 1;
        });
        passes
    }
}

impl Drawer {
    /// A mask with these values, one byte for a pixel.
    fn coverage(&self, [width, height]: [u32; 2], values: &[u8]) -> wgpu::TextureView {
        let mask = texture(
            &self.device,
            "page polygon",
            [width, height],
            MASK_FORMAT,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        );
        self.queue.write_texture(
            mask.as_image_copy(),
            values,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width),
                rows_per_image: Some(height),
            },
            mask.size(),
        );
        mask.create_view(&Default::default())
    }

    pub(super) fn encode(
        &mut self,
        frame: &mut Frame,
        cache: &GlyphCache,
        target: Target<'_>,
        viewport: Bounds,
    ) {
        let Target {
            encoder,
            view,
            size,
            format,
            rect,
            underlay,
            ..
        } = target;
        let mut stack = vec![Attachment {
            view,
            // A tile occupies the entire attachment, with document-space bounds.
            bounds: if rect.is_some() {
                Bounds::full(size)
            } else {
                viewport
            },
            format,
            // A sub-rectangle's replacement quad is in the bounded command stream.
            clear: underlay.filter(|_| rect.is_none()).map(|color| {
                let a = f64::from(color.a) / 255.;
                wgpu::Color {
                    r: f64::from(color.r) / 255. * a,
                    g: f64::from(color.g) / 255. * a,
                    b: f64::from(color.b) / 255. * a,
                    a,
                }
            }),
        }];
        self.geometry(format);
        if !frame.layer_sizes.is_empty() {
            self.geometry(PAGE_FORMAT);
        }
        let mut left = std::mem::take(&mut self.surfaces);
        let layers: Vec<_> = frame
            .layer_sizes
            .iter()
            .map(|&size| surface(&mut left, &self.device, size, PAGE_FORMAT))
            .collect();
        let mut commands = Commands::default();
        let mut masks: Option<Masks> = None;
        let glyphs = frame.ops.iter().map(|op| match op {
            Op::Paint(_, Primitive::Glyphs(quads)) => quads.len(),
            _ => 0,
        });
        let mut instances = PageInstances::new(&self.device, glyphs.sum());
        let mut i = 0;
        while i < frame.ops.len() {
            match &frame.ops[i] {
                Op::Begin {
                    bounds, end, slot, ..
                } => {
                    let bounds = bounds.intersection(viewport);
                    if bounds.is_empty() {
                        i = *end + 1;
                        continue;
                    }
                    let view = &layers[*slot];
                    stack.push(Attachment {
                        view,
                        bounds,
                        format: PAGE_FORMAT,
                        clear: Some(wgpu::Color::TRANSPARENT),
                    });
                }
                Op::End(begin) => {
                    let Op::Begin { opacity, cut, .. } = &frame.ops[*begin] else {
                        unreachable!()
                    };
                    let mut layer = stack.pop().unwrap();
                    if layer.clear.is_some() {
                        drop(layer.pass(encoder));
                        frame.report.passes += 1;
                    }
                    let bounds = layer.bounds;
                    let target = stack.last_mut().unwrap();
                    // A polygon can make the layer around this one smaller than it.
                    let s = bounds.intersection(target.bounds);
                    if s.is_empty() {
                        i += 1;
                        continue;
                    }
                    let cut = cut.as_ref().map(|cut| {
                        let coverage = cut.coverage(bounds);
                        self.coverage([bounds.w, bounds.h], &coverage)
                    });
                    let mut pass = target.pass(encoder);
                    frame.report.passes += 1;
                    pass.set_scissor_rect(s.x - target.bounds.x, s.y - target.bounds.y, s.w, s.h);
                    self.geometry[&target.format].draw(
                        &self.device,
                        &self.queue,
                        &mut commands,
                        &mut pass,
                        Paint {
                            shape: &Shape::composite(bounds, layer.view.texture(), *opacity),
                            target: target.bounds,
                            image: Some(layer.view),
                            mask: cut.as_ref().map(|view| (view, bounds)),
                        },
                    );
                    commands.flush(&mut pass);
                    frame.report.layers += 1;
                }
                Op::Paint(..) => {
                    let batch = Batch::new(&frame.ops, &frame.masks, i);
                    let mask = if !batch.masks.is_empty() {
                        let masks = masks.get_or_insert_with(|| {
                            self.geometry(MASK_FORMAT);
                            Masks {
                                views: [(); 2].map(|()| {
                                    let size = [viewport.w, viewport.h];
                                    surface(&mut left, &self.device, size, MASK_FORMAT)
                                }),
                                cached: MaskCache::default(),
                                last: 0,
                                bounds: viewport,
                            }
                        });
                        frame.report.passes +=
                            masks.render(&batch.masks, &frame.masks, self, encoder, &mut commands);
                        Some((&masks.views[masks.last], viewport))
                    } else {
                        None
                    };
                    let target = stack.last_mut().unwrap();
                    let mut pass = target.pass(encoder);
                    frame.report.passes += 1;
                    let mut scissor = None;
                    while i < batch.end {
                        let Op::Paint(clip, primitive) = &frame.ops[i] else {
                            unreachable!()
                        };
                        let mask = mask.filter(|_| clip.mask.is_some());
                        let s = clip.scissor.intersection(target.bounds);
                        if s.is_empty() {
                            i += 1;
                            continue;
                        }
                        if scissor != Some(s) {
                            // What waits belongs to the scissor before this one.
                            commands.flush(&mut pass);
                            pass.set_scissor_rect(
                                s.x - target.bounds.x,
                                s.y - target.bounds.y,
                                s.w,
                                s.h,
                            );
                            scissor = Some(s);
                        }
                        match primitive {
                            Primitive::Shape(shape, image) => {
                                let image = image.map(|index| match &frame.images[&index] {
                                    Image::Ready(view) => view,
                                    _ => unreachable!(),
                                });
                                self.geometry[&target.format].draw(
                                    &self.device,
                                    &self.queue,
                                    &mut commands,
                                    &mut pass,
                                    Paint {
                                        shape,
                                        target: target.bounds,
                                        image,
                                        mask,
                                    },
                                );
                            }
                            Primitive::Glyphs(quads) => {
                                commands.flush(&mut pass);
                                let text = self.text.entry(target.format).or_insert_with(|| {
                                    Text::new_page(&self.device, cache, target.format)
                                });
                                let b = target.bounds;
                                let batches = text.draw_page(
                                    &self.device,
                                    cache,
                                    &mut instances,
                                    &mut pass,
                                    (b.w, b.h),
                                    quads,
                                    [b.x, b.y],
                                    mask.map(|(v, m)| (v, [m.x, m.y])),
                                );
                                frame.report.draws += batches;
                                frame.report.batches += batches;
                            }
                        }
                        i += 1;
                    }
                    commands.flush(&mut pass);
                    continue;
                }
            }
            i += 1;
        }
        if stack[0].clear.is_some() {
            drop(stack[0].pass(encoder));
            frame.report.passes += 1;
        }
        commands.upload(&self.queue);
        instances.upload(&self.queue);
        self.surfaces = layers;
        self.surfaces
            .extend(masks.into_iter().flat_map(|masks| masks.views));
        frame.report.draws += commands.draws;
    }
}
