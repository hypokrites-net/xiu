use super::*;
use crate::glyphs::{MissingBoxes, strike, terminal_key};
use xiu_draw::headless_device;
use xiu_draw::text::{Quad, Text};
use xiu_glyphs::{Bitmap, GlyphCache, GlyphKey};

#[test]
fn mask_coverage_multiplies_half_alpha_tint_over_white() {
    let Some(HeadlessDevice {
        backend,
        device,
        queue,
        ..
    }) = headless_device()
    else {
        return;
    };
    let mut cache = GlyphCache::new(&device, &queue, 5 * 16 * 16).unwrap();
    let key = terminal_key(strike(&MissingBoxes::new(1.), 1.), "x", [3, 1], [0; 32]);
    cache.begin_frame();
    let place = cache
        .get(&device, &key, &mut |_: &GlyphKey| {
            Some(Bitmap {
                width: 3,
                height: 1,
                left: 0,
                top: 0,
                pixels: vec![0, 128, 255].into(),
            })
        })
        .unwrap();

    let mut text = Text::new(&device, &cache, FORMAT);
    text.upload_terminal(
        &device,
        &queue,
        &cache,
        (3, 1),
        [Quad {
            rect: [0., 0., 3., 1.],
            tint: [0., 0., 0., 0.5],
            placement: Some(place),
        }],
    );
    let target = snapshot_texture(&device, FORMAT, 3, 1);
    let view = target.create_view(&Default::default());
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::WHITE),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        text.draw(&mut pass);
    }
    queue.submit([encoder.finish()]);
    let rgba = read_pixels(&device, &queue, &target, 3, 1, backend).unwrap();
    // Black at 50% over white: 255 - 0.5 * coverage. UNORM blending can round either way.
    for (pixel, expected) in rgba
        .as_chunks::<4>()
        .0
        .iter()
        .zip([255..=255, 191..=192, 127..=128])
    {
        let [r, g, b, a] = *pixel;
        assert_eq!([g, b, a], [r, r, 255]);
        assert!(expected.contains(&r), "expected grey {expected:?}, got {r}");
    }
}
