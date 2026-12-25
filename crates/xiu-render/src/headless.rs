//! CPU side of a native terminal frame, including submission on a no-op device.
use super::{CellLook, GlyphCache, Painter, Prepared, TermExtras, fonts};
use xiu_core::controls::Chrome;
use xiu_term::Term;

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const SIZE: (u32, u32) = (3072, 1800);

pub struct Headless {
    device: xiu_glyphs::SharedDevice,
    queue: wgpu::Queue,
    cache: GlyphCache,
    painter: Painter,
    target: wgpu::TextureView,
}

impl Headless {
    pub fn open() -> Self {
        let (device, queue) = wgpu::Device::noop(&Default::default());
        let device = std::sync::Arc::new(device);
        let cache = GlyphCache::for_renderer(&device, &queue);
        let glyphs = Box::new(fonts::system_glyphs(1.));
        let painter = Painter::new(&device, &queue, &cache, FORMAT, glyphs, 1.);
        let target = device
            .create_texture(&wgpu::TextureDescriptor {
                label: None,
                size: wgpu::Extent3d {
                    width: SIZE.0,
                    height: SIZE.1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            })
            .create_view(&Default::default());
        Self {
            device,
            queue,
            cache,
            painter,
            target,
        }
    }

    pub fn prepare(&mut self, term: &Term, identity: u64, extras: &TermExtras) -> Prepared {
        self.cache.begin_frame();
        let look = CellLook {
            identity,
            ..CellLook::LINE_SHELL
        };
        self.painter.prepare_viewport(
            &self.device,
            &self.queue,
            &mut self.cache,
            SIZE,
            term,
            look,
            extras,
        )
    }

    pub fn submit(&mut self, frame: Prepared) {
        self.painter.paint_prepared(
            &self.device,
            &self.queue,
            &self.target,
            SIZE,
            frame,
            None,
            Chrome::at_start(true),
        );
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("no-op device finishes");
    }
}
