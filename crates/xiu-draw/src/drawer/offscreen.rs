use super::*;

impl Drawer {
    /// Draw the whole document over white and return straight RGBA8. This convenience
    /// entry owns a complete frame. Submit any prior uses of the cache before calling.
    /// Documents up to 32 Mi pixels are split at the device limit or 8192 per side.
    /// Draw, layer and batch counts include all tiles. Resource counts are per document.
    pub fn render_offscreen(
        &mut self,
        list: &DisplayList,
        scale: f32,
        cache: &mut GlyphCache,
        rasterizer: &mut dyn PageRasterizer,
        images: &mut dyn ImageSource,
    ) -> Result<(Rgba8Image, DrawReport), DrawError> {
        self.render_tiles(list, scale, cache, rasterizer, images, self.side_limit())
    }

    fn render_tiles(
        &mut self,
        list: &DisplayList,
        scale: f32,
        cache: &mut GlyphCache,
        rasterizer: &mut dyn PageRasterizer,
        images: &mut dyn ImageSource,
        side: u32,
    ) -> Result<(Rgba8Image, DrawReport), DrawError> {
        check_list(list)?;
        let size = [list.size.width, list.size.height].map(|v| (v * scale).ceil().max(1.) as u32);
        Self::check_size(scale, size)?;
        cache.view(&self.device, Kind::Mask)?;
        cache.begin_frame();
        // Keep the root and all positions in document pixels. In particular, converting a
        // tile offset to CSS pixels and back can change subpixel bins and rounded baselines.
        let root = crate::geometry::Affine::root(scale, [0.; 2], [0; 2]);
        let mut frame = self.prepare(
            list,
            None,
            scale,
            cache,
            rasterizer,
            images,
            Bounds::full(size),
            None,
            root,
            [0.; 2],
        )?;
        let [width, height] = size;
        let mut image = Rgba8Image {
            width,
            height,
            pixels: vec![0; (width * height * 4) as usize],
        };
        for y in (0..height).step_by(side as usize) {
            for x in (0..width).step_by(side as usize) {
                let tile = Bounds {
                    x,
                    y,
                    w: side.min(width - x),
                    h: side.min(height - y),
                };
                frame.budget(tile)?;
                let size = [tile.w, tile.h];
                let tex = texture(
                    &self.device,
                    "page readback target",
                    size,
                    PAGE_FORMAT,
                    wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                );
                let view = tex.create_view(&Default::default());
                let mut encoder = self.device.create_command_encoder(&Default::default());
                self.encode(
                    &mut frame,
                    cache,
                    Target {
                        encoder: &mut encoder,
                        view: &view,
                        origin: [0.; 2],
                        rect: None,
                        size,
                        format: PAGE_FORMAT,
                        underlay: Some(Color::WHITE),
                    },
                    tile,
                );
                // With a white underlay every pixel is opaque, so associated and straight
                // channels coincide. Finish this tile before allocating its successor.
                self.read_tile(encoder, &tex, &mut image, x, y)?;
            }
        }
        Ok((image, frame.report))
    }

    #[cfg(test)]
    pub(super) fn read_pixels(
        &self,
        encoder: wgpu::CommandEncoder,
        tex: &wgpu::Texture,
    ) -> Result<Vec<u8>, DrawError> {
        let mut image = Rgba8Image {
            width: tex.width(),
            height: tex.height(),
            pixels: vec![0; (tex.width() * tex.height() * 4) as usize],
        };
        self.read_tile(encoder, tex, &mut image, 0, 0)?;
        Ok(image.pixels)
    }

    fn read_tile(
        &self,
        mut encoder: wgpu::CommandEncoder,
        tex: &wgpu::Texture,
        image: &mut Rgba8Image,
        x: u32,
        y: u32,
    ) -> Result<(), DrawError> {
        let (width, height) = (tex.width(), tex.height());
        let row = width * 4;
        let stride = row.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("page readback rows"),
            size: u64::from(stride) * u64::from(height),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            tex.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(stride),
                    rows_per_image: Some(height),
                },
            },
            tex.size(),
        );
        self.queue.submit([encoder.finish()]);
        let (send, recv) = std::sync::mpsc::channel();
        buffer.map_async(wgpu::MapMode::Read, .., move |r| {
            let _ = send.send(r);
        });
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|e| DrawError::Readback(e.to_string()))?;
        recv.recv()
            .map_err(|e| DrawError::Readback(e.to_string()))?
            .map_err(|e| DrawError::Readback(e.to_string()))?;
        {
            let data = buffer
                .get_mapped_range(..)
                .map_err(|e| DrawError::Readback(format!("{e:?}")))?;
            let start = ((y * image.width + x) * 4) as usize;
            let rows = image.pixels[start..].chunks_mut(image.width as usize * 4);
            for (out, line) in rows.zip(data.chunks_exact(stride as usize)) {
                out[..row as usize].copy_from_slice(&line[..row as usize]);
            }
        }
        buffer.unmap();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lhtml_display_list::{DisplayItem, Point, Rect, Sides, Size};

    #[test]
    fn forced_tiles_match_one_attachment_across_layers_clips_images_and_text() {
        use lhtml_display_list::{FontIndex, Glyph, ImageIndex, TextRun};
        let Some(gpu) = crate::headless_device() else {
            return;
        };
        let mut drawer = Drawer::new(&gpu.device, &gpu.queue);
        let mut list =
            DisplayList::from_bytes(include_bytes!("../../tests/fixtures/hello.lhdl")).unwrap();
        list.size = Size {
            width: 29.,
            height: 23.,
        };
        list.items = vec![
            DisplayItem::PushStackingContext {
                z_index: 0,
                opacity: 0.75,
            },
            DisplayItem::PushClip {
                rect: Rect::new(1.5, 2.25, 26., 19.),
                radii: None,
            },
            DisplayItem::Image {
                image: ImageIndex(0),
                rect: Rect::new(0., 0., 28., 21.),
                rendering: lhtml_display_list::ImageRendering::Pixelated,
            },
            DisplayItem::PushStackingContext {
                z_index: 1,
                opacity: 0.5,
            },
            DisplayItem::Text(TextRun {
                font: FontIndex(0),
                size: 10.,
                color: Color::BLACK,
                origin: Point { x: 8.1, y: 16. },
                glyphs: vec![Glyph {
                    id: 'A' as u32,
                    x: 0.,
                    y: 0.,
                }],
                text: "A".into(),
                clusters: vec![0],
            }),
            DisplayItem::PopStackingContext,
            DisplayItem::PopClip,
            DisplayItem::PopStackingContext,
        ];
        let mut render = |side| {
            let mut cache = GlyphCache::for_renderer(&gpu.device, &gpu.queue);
            let mut calls = 0;
            let (image, report) = drawer
                .render_tiles(
                    &list,
                    1.25,
                    &mut cache,
                    &mut (),
                    &mut |_| {
                        calls += 1;
                        Some(Rgba8Image {
                            width: 2,
                            height: 1,
                            pixels: vec![255, 0, 0, 255, 0, 0, 255, 255],
                        })
                    },
                    side,
                )
                .unwrap();
            assert_eq!(calls, 1);
            assert_eq!(report.atlas_misses, 1);
            assert_eq!(report.skipped, Skipped::default());
            (image, report.layers)
        };
        let (single, layers) = render(64);
        let (tiled, tile_layers) = render(16);
        assert_eq!(layers, 2);
        assert!(tile_layers > layers);
        assert_eq!((tiled.width, tiled.height), (37, 29));
        for (i, (a, b)) in tiled
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .zip(single.pixels.as_chunks::<4>().0)
            .enumerate()
        {
            assert_eq!(a, b, "pixel ({}, {})", i % 37, i / 37);
        }
    }

    /// Where an edge covers exactly half of a pixel, the place of the tile rounds it up or down.
    #[test]
    fn a_polygon_over_several_tiles_is_the_one_of_a_single_attachment() {
        let Some(gpu) = crate::headless_device() else {
            return;
        };
        let mut drawer = Drawer::new(&gpu.device, &gpu.queue);
        let mut cache = GlyphCache::for_renderer(&gpu.device, &gpu.queue);
        let mut list = DisplayList::new(Size {
            width: 29.,
            height: 23.,
        });
        let points = [[14., 0.], [29., 12.], [12., 23.], [0., 9.]];
        list.items = vec![
            DisplayItem::PushPolygonClip {
                points: points.map(|[x, y]| Point { x, y }).to_vec(),
                rule: lhtml_display_list::FillRule::NonZero,
                frame: None,
            },
            fill(0., 11., Color::BLACK),
            fill(11., 12., Color::rgba(255, 0, 0, 255)),
            DisplayItem::PopPolygonClip,
        ];
        let mut render = |side| {
            drawer
                .render_tiles(&list, 1.25, &mut cache, &mut (), &mut (), side)
                .unwrap()
        };
        let ((single, one), (tiled, many)) = (render(64), render(16));
        assert_eq!(one.layers, 1);
        assert!(many.layers > 4);
        assert!(single.pixels.contains(&0));
        for (i, (a, b)) in tiled.pixels.iter().zip(&single.pixels).enumerate() {
            let at = i / 4;
            assert!(a.abs_diff(*b) <= 1, "pixel ({}, {})", at % 37, at / 37);
        }
    }

    /// Draw a page over an existing opaque blue scene and read the attachment.
    fn draw_viewport(
        drawer: &mut Drawer,
        cache: &mut GlyphCache,
        list: &DisplayList,
        size: [u32; 2],
        rect: Option<[u32; 4]>,
        scale: f32,
        scroll_y: f32,
    ) -> Vec<[u8; 4]> {
        let tex = texture(
            &drawer.device,
            "page viewport probe",
            size,
            PAGE_FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        );
        let view = tex.create_view(&Default::default());
        let mut encoder = drawer.device.create_command_encoder(&Default::default());
        drop(encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLUE),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        }));
        cache.begin_frame();
        drawer
            .draw(
                list,
                scale,
                cache,
                &mut (),
                &mut (),
                Target {
                    encoder: &mut encoder,
                    view: &view,
                    format: PAGE_FORMAT,
                    size,
                    rect,
                    origin: [0., scroll_y],
                    underlay: Some(Color::rgba(255, 0, 0, 128)),
                },
            )
            .unwrap();
        drawer
            .read_pixels(encoder, &tex)
            .unwrap()
            .as_chunks::<4>()
            .0
            .to_vec()
    }

    #[test]
    fn rectangle_matches_full_target_and_preserves_surroundings() {
        let Some(gpu) = crate::headless_device() else {
            return;
        };
        let mut drawer = Drawer::new(&gpu.device, &gpu.queue);
        let mut cache = GlyphCache::for_renderer(&gpu.device, &gpu.queue);
        let mut list = DisplayList::new(Size {
            width: 40.,
            height: 40.,
        });
        list.items = vec![
            DisplayItem::PushStackingContext {
                z_index: 0,
                opacity: 0.5,
            },
            DisplayItem::PushClip {
                rect: Rect::new(-1., 4.25, 44., 10.),
                radii: None,
            },
            DisplayItem::Rect {
                rect: Rect::new(-5., -5., 50., 50.),
                color: Color::BLACK,
                radii: None,
            },
            DisplayItem::PopClip,
            DisplayItem::PopStackingContext,
            DisplayItem::Rect {
                rect: Rect::new(30., 30., 20., 20.),
                color: Color::WHITE,
                radii: None,
            },
        ];
        let reference = draw_viewport(&mut drawer, &mut cache, &list, [40; 2], None, 1., 0.);
        assert_eq!(reference[0], [128, 0, 0, 128]);
        assert_eq!(reference[39 * 40 + 39], [255; 4]);
        assert_ne!(reference[8 * 40], reference[0]);
        let actual = draw_viewport(
            &mut drawer,
            &mut cache,
            &list,
            [64; 2],
            Some([10, 20, 40, 40]),
            1.,
            0.,
        );
        for y in 0..64 {
            for x in 0..64 {
                let expected = if (10..50).contains(&x) && (20..60).contains(&y) {
                    reference[(y - 20) * 40 + (x - 10)]
                } else {
                    [0, 0, 255, 255]
                };
                assert_eq!(actual[y * 64 + x], expected, "pixel ({x}, {y})");
            }
        }
    }

    fn fill(y: f32, height: f32, color: Color) -> DisplayItem {
        DisplayItem::Rect {
            rect: Rect::new(0., y, 40., height),
            color,
            radii: None,
        }
    }

    fn sticky(frame: Option<u32>, y: f32, top: Option<f32>, bottom: Option<f32>) -> DisplayItem {
        DisplayItem::PushSticky {
            frame,
            rect: Rect::new(0., y, 40., 10.),
            insets: Sides {
                top,
                right: None,
                bottom,
                left: None,
            },
            bounds: Rect::new(0., 0., 40., 140.),
        }
    }

    #[test]
    fn boxes_that_stick_to_the_page_follow_the_scroll_position() {
        use lhtml_display_list::{FontIndex, Glyph, TextRun};
        const GREEN: Color = Color::rgba(0, 255, 0, 255);
        let mut list = DisplayList::new(Size {
            width: 40.,
            height: 60.,
        });
        list.size.height = 200.;
        let hello =
            DisplayList::from_bytes(include_bytes!("../../tests/fixtures/hello.lhdl")).unwrap();
        list.fonts = hello.fonts;
        let letter = DisplayItem::Text(TextRun {
            font: FontIndex(0),
            size: 8.,
            color: Color::rgba(255, 0, 0, 255),
            origin: Point { x: 10., y: 28. },
            glyphs: vec![Glyph {
                id: 'A' as u32,
                x: 0.,
                y: 0.,
            }],
            text: "A".into(),
            clusters: vec![0],
        });
        // A head that starts at 20 and a foot whose place is at 130, which the engine wrote at the
        // foot of the first window. In the head is one more box that sticks 5 pixels lower.
        list.items = vec![
            sticky(None, 20., Some(0.), None),
            fill(20., 10., Color::WHITE),
            sticky(None, 22., Some(5.), None),
            fill(22., 1., Color::BLACK),
            DisplayItem::PopSticky,
            letter,
            DisplayItem::PopSticky,
            sticky(None, 130., None, Some(0.)),
            fill(50., 10., GREEN),
            DisplayItem::PopSticky,
        ];
        assert_eq!(list.validate(), Ok(()));
        assert_eq!(crate::stuck(&list, [0.; 2]), []);
        let head = |by| crate::Stuck {
            item: 0,
            fixed: false,
            written: Rect::new(0., 20., 40., 10.),
            by: [0., by],
        };
        let foot = |by| crate::Stuck {
            item: 7,
            fixed: false,
            written: Rect::new(0., 50., 40., 10.),
            by: [0., by],
        };
        assert_eq!(crate::stuck(&list, [0., 10.]), [foot(10.)]);
        assert_eq!(crate::stuck(&list, [0., 50.])[0], head(30.));
        // Neither leaves the block it is in.
        let far = crate::stuck(&list, [0., 140.]);
        assert_eq!((far[0], *far.last().unwrap()), (head(110.), foot(80.)));

        let Some(gpu) = crate::headless_device() else {
            return;
        };
        let mut drawer = Drawer::new(&gpu.device, &gpu.queue);
        let mut cache = GlyphCache::for_renderer(&gpu.device, &gpu.queue);
        for scale in [1, 2] {
            // scroll, then the first row of the head, of the line in it and of the foot
            for (scroll, white, black, green) in [(0, 20, 22, 50), (10, 10, 12, 50), (50, 0, 5, 50)]
            {
                let side = 60 * scale;
                let size = [40, side as u32];
                let actual = draw_viewport(
                    &mut drawer,
                    &mut cache,
                    &list,
                    size,
                    None,
                    scale as f32,
                    scroll as f32,
                );
                let first = |color: [u8; 4]| {
                    let row = |y: &usize| actual[y * 40 + 6] == color;
                    (0..side).find(row).map(|y| y / scale)
                };
                assert_eq!(
                    [
                        first([255; 4]),
                        first([0, 0, 0, 255]),
                        first([0, 255, 0, 255])
                    ],
                    [Some(white), Some(black), Some(green)],
                    "scroll {scroll}, scale {scale}"
                );
                // The letter is on the head.
                let red = |y: &usize| actual[y * 40..][..40].contains(&[255, 0, 0, 255]);
                let rows: Vec<_> = (0..side).filter(red).collect();
                let head = white * scale..(white + 10) * scale;
                assert!(
                    !rows.is_empty() && rows.iter().all(|y| head.contains(y)),
                    "scroll {scroll}, scale {scale}: {rows:?}"
                );
            }
        }
    }

    #[test]
    fn a_fixed_box_stays_in_the_window_with_what_it_holds() {
        use lhtml_display_list::{FontIndex, FormatVersion, Glyph, TextRun};
        let mut list = DisplayList::new(Size {
            width: 40.,
            height: 60.,
        });
        list.version = FormatVersion::CURRENT;
        list.size.height = 40_000.;
        let hello =
            DisplayList::from_bytes(include_bytes!("../../tests/fixtures/hello.lhdl")).unwrap();
        list.fonts = hello.fonts;
        let bar = Rect::new(0., 40., 40., 12.);
        let clip = |y, height| DisplayItem::PushClip {
            rect: Rect::new(0., y, 40., height),
            radii: None,
        };
        // The bar is in a box that sticks, and holds a clip, a line that is moved in it and a
        // letter. A line of the page comes after it.
        list.items = vec![
            sticky(None, 20., Some(0.), None),
            DisplayItem::PushFixed { rect: bar },
            fill(40., 12., Color::WHITE),
            clip(40., 8.),
            DisplayItem::PushTransform {
                matrix: [1., 0., 0., 1., 0., 5.],
            },
            fill(40., 9., Color::BLACK),
            DisplayItem::PopTransform,
            DisplayItem::PopClip,
            DisplayItem::Text(TextRun {
                font: FontIndex(0),
                size: 8.,
                color: Color::rgba(255, 0, 0, 255),
                origin: Point { x: 20., y: 51. },
                glyphs: vec![Glyph {
                    id: 'A' as u32,
                    x: 0.,
                    y: 0.,
                }],
                text: "A".into(),
                clusters: vec![0],
            }),
            DisplayItem::PopFixed,
            DisplayItem::PopSticky,
            fill(30., 2., Color::rgba(0, 255, 0, 255)),
        ];
        assert_eq!(list.validate(), Ok(()));
        for by in [[0.; 2], [3., 25.]] {
            let boxes = crate::stuck(&list, by);
            assert_eq!(
                boxes.into_iter().find(|s| s.fixed),
                Some(crate::Stuck {
                    item: 1,
                    fixed: true,
                    written: bar,
                    by,
                })
            );
        }

        let Some(gpu) = crate::headless_device() else {
            return;
        };
        let mut drawer = Drawer::new(&gpu.device, &gpu.queue);
        let mut cache = GlyphCache::for_renderer(&gpu.device, &gpu.queue);
        for scale in [1., 1.5, 2.] {
            let side = (60. * scale) as usize;
            let mut draw = |scroll| {
                draw_viewport(
                    &mut drawer,
                    &mut cache,
                    &list,
                    [40, side as u32],
                    None,
                    scale,
                    scroll,
                )
            };
            let still = draw(0.);
            let row = |y: f32| (y * scale) as usize * 40;
            assert_eq!(still[row(42.)], [255; 4]);
            assert_eq!(still[row(46.)], [0, 0, 0, 255]);
            assert_eq!(still[row(49.)], [255; 4]);
            assert!(still.iter().any(|p| p[0] > p[1]), "no letter at {scale}");
            assert_eq!(still[row(30.) + 40], [0, 255, 0, 255]);
            for scroll in [10., 30_000.3] {
                let moved = draw(scroll);
                // The bar, to the pixel, and the page elsewhere.
                assert_eq!(moved[row(40.)..row(52.)], still[row(40.)..row(52.)]);
                assert_ne!(moved[row(30.) + 40], [0, 255, 0, 255], "{scale} {scroll}");
            }
            assert_eq!(draw(10.)[row(20.) + 40], [0, 255, 0, 255]);
        }
    }

    #[test]
    fn a_scroll_frame_clips_and_keeps_what_it_holds_in_place() {
        let mut list = DisplayList::new(Size {
            width: 40.,
            height: 60.,
        });
        list.size.height = 100.;
        let framed = |list: &mut DisplayList| {
            list.items = vec![
                DisplayItem::PushScrollFrame {
                    id: 3,
                    clip: Rect::new(0., 10., 40., 20.),
                    content: Size {
                        width: 40.,
                        height: 90.,
                    },
                    offset: Point { x: 0., y: 30. },
                },
                fill(-20., 90., Color::BLACK),
                sticky(Some(3), 0., Some(0.), None),
                fill(10., 5., Color::WHITE),
                DisplayItem::PopSticky,
                DisplayItem::PopScrollFrame,
            ];
        };
        framed(&mut list);
        assert_eq!(list.validate(), Ok(()));
        assert_eq!(crate::stuck(&list, [0., 40.]), []);
        let Some(gpu) = crate::headless_device() else {
            return;
        };
        let mut drawer = Drawer::new(&gpu.device, &gpu.queue);
        let mut cache = GlyphCache::for_renderer(&gpu.device, &gpu.queue);
        let mut draw = |list: &DisplayList, scroll| {
            draw_viewport(&mut drawer, &mut cache, list, [40, 60], None, 1., scroll)
        };
        let whole = draw(&list, 0.);
        assert_eq!(whole[10 * 40], [255; 4]);
        assert_eq!(whole[15 * 40], [0, 0, 0, 255]);
        assert_eq!(whole[29 * 40], [0, 0, 0, 255]);
        assert_eq!((whole[9 * 40], whole[30 * 40]), (whole[0], whole[0]));
        assert_ne!(whole[0], [0, 0, 0, 255]);
        let scrolled = draw(&list, 8.);
        assert_eq!(scrolled[..52 * 40], whole[8 * 40..]);
        list.items = vec![
            DisplayItem::PushClip {
                rect: Rect::new(0., 10., 40., 20.),
                radii: None,
            },
            fill(-20., 90., Color::BLACK),
            fill(10., 5., Color::WHITE),
            DisplayItem::PopClip,
        ];
        assert_eq!(draw(&list, 0.), whole);
    }

    #[test]
    fn a_list_of_an_unknown_version_is_not_drawn() {
        use lhtml_display_list::FormatVersion;
        let Some(gpu) = crate::headless_device() else {
            return;
        };
        let mut drawer = Drawer::new(&gpu.device, &gpu.queue);
        let mut cache = GlyphCache::for_renderer(&gpu.device, &gpu.queue);
        let mut list = DisplayList::new(Size {
            width: 4.,
            height: 4.,
        });
        for (major, minor, known) in [(0, 2, true), (0, 5, true), (0, 6, false), (1, 0, false)] {
            list.version = FormatVersion { major, minor };
            let drawn = drawer.render_offscreen(&list, 1., &mut cache, &mut (), &mut ());
            match drawn {
                Ok(_) => assert!(known, "{major}.{minor}"),
                Err(DrawError::UnknownVersion(v)) => {
                    assert!(!known && v == list.version)
                }
                Err(e) => panic!("{major}.{minor}: {e}"),
            }
        }
    }

    #[test]
    fn rectangle_scroll_moves_by_css_origin_times_scale() {
        let Some(gpu) = crate::headless_device() else {
            return;
        };
        let mut drawer = Drawer::new(&gpu.device, &gpu.queue);
        let mut cache = GlyphCache::for_renderer(&gpu.device, &gpu.queue);
        let mut list = DisplayList::new(Size {
            width: 40.,
            height: 250.,
        });
        list.items.push(DisplayItem::Rect {
            rect: Rect::new(0., 102., 6., 4.),
            color: Color::WHITE,
            radii: None,
        });
        for scale in [1, 2] {
            for scroll in [0, 100] {
                let actual = draw_viewport(
                    &mut drawer,
                    &mut cache,
                    &list,
                    [40, 260],
                    Some([5, 7, 20, 235]),
                    scale as f32,
                    scroll as f32,
                );
                let rows: Vec<_> = (0..260)
                    .filter(|&y| actual[y * 40 + 6] == [255; 4])
                    .collect();
                let top = 7 + (102 - scroll) * scale;
                assert_eq!(
                    rows,
                    (top..top + 4 * scale).collect::<Vec<_>>(),
                    "scroll {scroll}, scale {scale}"
                );
            }
        }
    }

    #[test]
    fn scrolled_draws_in_one_submit_keep_underlay_and_own_uniforms() {
        let Some(gpu) = crate::headless_device() else {
            return;
        };
        let size = [4, 2];
        let format = wgpu::TextureFormat::Bgra8Unorm;
        let tex = texture(
            &gpu.device,
            "scroll probe",
            size,
            format,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        );
        let view = tex.create_view(&Default::default());
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        let mut drawer = Drawer::new(&gpu.device, &gpu.queue);
        let mut cache = GlyphCache::for_renderer(&gpu.device, &gpu.queue);
        cache.begin_frame();
        for (x, color, underlay) in [
            (14., Color::rgba(255, 0, 0, 255), Some(Color::WHITE)),
            (15., Color::rgba(0, 0, 255, 255), None),
        ] {
            let mut list = DisplayList::new(Size {
                width: 200.,
                height: 100.,
            });
            list.items.push(DisplayItem::Rect {
                rect: Rect::new(x, 23., 1., 2.),
                color,
                radii: None,
            });
            drawer
                .draw(
                    &list,
                    1.,
                    &mut cache,
                    &mut (),
                    &mut (),
                    Target {
                        encoder: &mut encoder,
                        view: &view,
                        format,
                        size,
                        origin: [13., 23.],
                        rect: None,
                        underlay,
                    },
                )
                .unwrap();
        }
        let raw = drawer.read_pixels(encoder, &tex).unwrap();
        let row = [
            [255, 255, 255, 255],
            [0, 0, 255, 255],
            [255, 0, 0, 255],
            [255, 255, 255, 255],
        ]
        .concat();
        assert_eq!(raw, row.repeat(2));
    }

    #[test]
    fn fractional_clips_intersect_before_modulating_paint() {
        let Some(gpu) = crate::headless_device() else {
            return;
        };
        let mut drawer = Drawer::new(&gpu.device, &gpu.queue);
        let mut cache = GlyphCache::for_renderer(&gpu.device, &gpu.queue);
        let mut list = DisplayList::new(Size {
            width: 4.,
            height: 1.,
        });
        for x in [0.25, 0.5] {
            list.items.push(DisplayItem::PushClip {
                rect: Rect::new(x, 0., 2., 1.),
                radii: None,
            });
        }
        list.items.extend([
            DisplayItem::Rect {
                rect: Rect::new(0., 0., 4., 1.),
                color: Color::rgba(0, 0, 0, 128),
                radii: None,
            },
            DisplayItem::PopClip,
            DisplayItem::PopClip,
        ]);
        let (image, _) = drawer
            .render_offscreen(&list, 1., &mut cache, &mut (), &mut ())
            .unwrap();
        // The child limits the left edge, the parent the right. Apply alpha
        // 128 to the resulting coverages (1/2, 1, 1/4, 0) just once.
        for (pixel, grey) in image
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .zip([191, 127, 223, 255])
        {
            assert!(pixel[0].abs_diff(grey) <= 1, "{pixel:?}, expected {grey}");
        }
    }

    /// A field clips its text at its sides alone, at any scale.
    #[test]
    fn a_clip_of_one_axis_leaves_every_row_of_the_other() {
        let Some(gpu) = crate::headless_device() else {
            return;
        };
        let mut drawer = Drawer::new(&gpu.device, &gpu.queue);
        let mut cache = GlyphCache::for_renderer(&gpu.device, &gpu.queue);
        for across in [false, true] {
            let turned = |x: f32, y: f32, w: f32, h: f32| {
                if across {
                    Rect::new(y, x, h, w)
                } else {
                    Rect::new(x, y, w, h)
                }
            };
            let mut list = DisplayList::new(Size {
                width: 40.,
                height: 40.,
            });
            list.items.extend([
                DisplayItem::PushClip {
                    rect: turned(5., -1e7, 20., 2e7),
                    radii: None,
                },
                DisplayItem::Rect {
                    rect: Rect::new(0., 0., 40., 40.),
                    color: Color::BLACK,
                    radii: None,
                },
                DisplayItem::PopClip,
            ]);
            let (image, _) = drawer
                .render_offscreen(&list, 1.5, &mut cache, &mut (), &mut ())
                .unwrap();
            assert_eq!((image.width, image.height), (60, 60));
            for at in 0..3600 {
                let (x, y) = if across {
                    (at / 60, at % 60)
                } else {
                    (at % 60, at / 60)
                };
                // From 7.5 to 37.5.
                let grey: u8 = match x {
                    8..37 => 0,
                    7 | 37 => 127,
                    _ => 255,
                };
                let is = image.pixels[at * 4];
                assert!(is.abs_diff(grey) <= 1, "{is} at {x}, {y}, across: {across}");
            }
        }
    }

    #[test]
    fn deep_clip_intersections_and_invalid_images_are_bounded() {
        use lhtml_display_list::{ImageDescriptor, ImageIndex, MAX_DEPTH};
        let Some(gpu) = crate::headless_device() else {
            return;
        };
        let mut drawer = Drawer::new(&gpu.device, &gpu.queue);
        let mut cache = GlyphCache::for_renderer(&gpu.device, &gpu.queue);
        let mut list = DisplayList::new(Size {
            width: 4.,
            height: 4.,
        });
        let clip = DisplayItem::PushClip {
            rect: Rect::new(0.25, 0., 2., 4.),
            radii: None,
        };
        list.items = vec![clip; MAX_DEPTH];
        list.items.push(DisplayItem::Rect {
            rect: Rect::new(0., 0., 4., 4.),
            color: Color::BLACK,
            radii: None,
        });
        list.items.extend(vec![DisplayItem::PopClip; MAX_DEPTH]);
        list.images.push(ImageDescriptor {
            url: "image".into(),
            media_type: None,
            width: 1,
            height: 1,
            fingerprint: None,
        });
        let image = DisplayItem::Image {
            image: ImageIndex(0),
            rect: Rect::new(0., 0., 4., 4.),
            rendering: Default::default(),
        };
        list.items.extend([image.clone(), image]);
        let mut calls = 0;
        let (result, report) = drawer
            .render_offscreen(&list, 1., &mut cache, &mut (), &mut |_| {
                calls += 1;
                Some(Rgba8Image {
                    width: u32::MAX,
                    height: u32::MAX,
                    pixels: vec![],
                })
            })
            .unwrap();
        assert_eq!(calls, 1);
        assert_eq!(report.skipped.image_limit, 2);
        let row = &result.pixels[16..32];
        // Intersecting a clip with itself must preserve both fractional edges.
        // Black over white at 3/4 and 1/4 coverage gives the single-clip greys.
        assert!(row[0].abs_diff(64) <= 2, "deeply clipped row {row:?}");
        assert_eq!(&row[4..8], &[0, 0, 0, 255]);
        assert!(row[8].abs_diff(191) <= 2, "deeply clipped row {row:?}");
        assert_eq!(&row[12..16], &[255; 4]);
    }
}
