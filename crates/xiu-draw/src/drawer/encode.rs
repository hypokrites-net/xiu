use super::frame::{Frame, Image, Mask, MaskCache, Op, Primitive};
use super::*;
use crate::geometry::{Commands, Paint, Shape};

struct Attachment<'a> {
    view: &'a wgpu::TextureView,
    format: wgpu::TextureFormat,
    bounds: Bounds,
}

fn pass<'a>(
    encoder: &'a mut wgpu::CommandEncoder,
    view: &wgpu::TextureView,
    load: wgpu::LoadOp<wgpu::Color>,
) -> wgpu::RenderPass<'a> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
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
    })
}

fn surface(
    device: &wgpu::Device,
    size: [u32; 2],
    format: wgpu::TextureFormat,
) -> wgpu::TextureView {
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
        id: usize,
        nodes: &[Mask],
        drawer: &Drawer,
        encoder: &mut wgpu::CommandEncoder,
        commands: &mut Commands,
    ) -> usize {
        let mut draws = 0;
        self.last = self.cached.visit(nodes, id, |node, out, input| {
            let mut pass = pass(
                encoder,
                &self.views[out],
                wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
            );
            drawer.geometry[&MASK_FORMAT].draw(
                &drawer.device,
                &drawer.queue,
                commands,
                &mut pass,
                Paint {
                    shape: &nodes[node].shape,
                    target: self.bounds,
                    image: None,
                    // Clip nodes intersect this parent in the shader. Only the final
                    // paint multiplies premultiplied colour by the resulting mask.
                    mask: input.map(|slot| (&self.views[slot], self.bounds)),
                },
            );
            draws += 1;
        });
        draws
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
        }];
        self.geometry(format);
        if !frame.layer_sizes.is_empty() {
            self.geometry(PAGE_FORMAT);
        }
        let layers: Vec<_> = frame
            .layer_sizes
            .iter()
            .map(|&size| surface(&self.device, size, PAGE_FORMAT))
            .collect();
        let mut commands = Commands::default();
        let mut masks = None;
        // A full attachment uses a plain clear, which needs no draw data.
        // A sub-rectangle's replacement quad is in the bounded command stream.
        if let (None, Some(color)) = (rect, underlay) {
            let a = f64::from(color.a) / 255.;
            let clear = wgpu::Color {
                r: f64::from(color.r) / 255. * a,
                g: f64::from(color.g) / 255. * a,
                b: f64::from(color.b) / 255. * a,
                a,
            };
            drop(pass(encoder, view, wgpu::LoadOp::Clear(clear)));
        }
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
                    drop(pass(
                        encoder,
                        view,
                        wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    ));
                    stack.push(Attachment {
                        view,
                        bounds,
                        format: PAGE_FORMAT,
                    });
                }
                Op::End(begin) => {
                    let Op::Begin { opacity, cut, .. } = &frame.ops[*begin] else {
                        unreachable!()
                    };
                    let layer = stack.pop().unwrap();
                    let bounds = layer.bounds;
                    let target = stack.last().unwrap();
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
                    let mut pass = pass(encoder, target.view, wgpu::LoadOp::Load);
                    pass.set_scissor_rect(s.x - target.bounds.x, s.y - target.bounds.y, s.w, s.h);
                    self.geometry[&target.format].draw(
                        &self.device,
                        &self.queue,
                        &mut commands,
                        &mut pass,
                        Paint {
                            shape: &Shape::composite(bounds, *opacity),
                            target: target.bounds,
                            image: Some(layer.view),
                            mask: cut.as_ref().map(|view| (view, bounds)),
                        },
                    );
                    frame.report.layers += 1;
                    frame.report.draws += 1;
                }
                Op::Paint(clip, _) => {
                    // Consecutive paints sharing a coverage mask need only one render pass.
                    let id = clip.mask;
                    let mask = if let Some(id) = id {
                        let masks = masks.get_or_insert_with(|| {
                            self.geometry(MASK_FORMAT);
                            Masks {
                                views: [(); 2].map(|()| {
                                    surface(&self.device, [viewport.w, viewport.h], MASK_FORMAT)
                                }),
                                cached: MaskCache::default(),
                                last: 0,
                                bounds: viewport,
                            }
                        });
                        frame.report.draws +=
                            masks.render(id, &frame.masks, self, encoder, &mut commands);
                        Some((&masks.views[masks.last], viewport))
                    } else {
                        None
                    };
                    let target = stack.last().unwrap();
                    let mut pass = pass(encoder, target.view, wgpu::LoadOp::Load);
                    while let Some(Op::Paint(clip, primitive)) = frame.ops.get_mut(i) {
                        if clip.mask != id {
                            break;
                        }
                        let s = clip.scissor.intersection(target.bounds);
                        if s.is_empty() {
                            i += 1;
                            continue;
                        }
                        pass.set_scissor_rect(
                            s.x - target.bounds.x,
                            s.y - target.bounds.y,
                            s.w,
                            s.h,
                        );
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
                                frame.report.draws += 1;
                            }
                            Primitive::Glyphs(quads) => {
                                let text = self.text.entry(target.format).or_insert_with(|| {
                                    Text::new_page(&self.device, cache, target.format)
                                });
                                let b = target.bounds;
                                let upload = text.upload_page(
                                    &self.device,
                                    cache,
                                    (b.w, b.h),
                                    quads,
                                    [b.x, b.y],
                                    mask.map(|(v, m)| (v, [m.x, m.y])),
                                );
                                text.draw_page(&mut pass, &upload);
                                frame.report.draws += upload.batches();
                                frame.report.batches += upload.batches();
                            }
                        }
                        i += 1;
                    }
                    continue;
                }
            }
            i += 1;
        }
    }
}
