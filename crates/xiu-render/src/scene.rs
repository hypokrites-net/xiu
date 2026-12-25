//! Data for the console draw. Creation of GPU resources and frame ownership
//! stay in the painter. Moving a panel has just one destination, its uniform.

use wgpu::{FilterMode, MipmapFilterMode};
use xiu_core::scene::{Camera, Matrix};

pub const SHADER: &str = include_str!("scene/panel.wgsl");

/// The upload payload is a bytemuck Pod array of two column-major matrices.
pub type UniformData = [Matrix; 2];

/// Named fields for the two WGSL members, in binding order.
#[repr(C, align(16))]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PanelUniform {
    pub projection: Matrix,
    pub model: Matrix,
}

impl PanelUniform {
    pub fn new(camera: &Camera) -> Self {
        Self {
            projection: camera.projection(),
            model: camera.model(),
        }
    }

    pub fn data(&self) -> UniformData {
        [self.projection, self.model]
    }

    /// Use the same explicit little-endian encoding as the strips.
    pub fn bytes(&self) -> [u8; 128] {
        let mut bytes = [0; 128];
        for (word, value) in bytes
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(self.data().as_flattened().as_flattened())
        {
            *word = value.to_le_bytes();
        }
        bytes
    }

    /// Call with the same uniform buffer used at creation. The strip comes
    /// from vertex_index. Neither the console nor any geometry is an input.
    pub fn update(&mut self, camera: &Camera, write_uniform: impl FnOnce(&[u8; 128])) {
        let next = Self::new(camera);
        if *self != next {
            write_uniform(&next.bytes());
            *self = next;
        }
    }
}

pub fn depth_state() -> wgpu::DepthStencilState {
    wgpu::DepthStencilState {
        format: wgpu::TextureFormat::Depth24Plus,
        depth_write_enabled: Some(true),
        depth_compare: Some(wgpu::CompareFunction::LessEqual),
        stencil: Default::default(),
        bias: Default::default(),
    }
}

pub const DEPTH_OPS: wgpu::Operations<f32> = wgpu::Operations {
    load: wgpu::LoadOp::Clear(1.0),
    store: wgpu::StoreOp::Discard,
};

/// Build the two bind groups once per texture. Flat samples its level-zero
/// view, filtered samples a view spanning the whole chain.
pub struct Sampling {
    pub levels: u32,
    pub flat: wgpu::SamplerDescriptor<'static>,
    pub filtered: wgpu::SamplerDescriptor<'static>,
}

impl Sampling {
    /// Use 1 when anisotropy is unsupported. wgpu caps it at 16.
    pub fn new((width, height): (u32, u32), max_anisotropy: u16) -> Self {
        let levels = width.max(height).max(1).ilog2() + 1;
        Self {
            levels,
            flat: wgpu::SamplerDescriptor {
                lod_max_clamp: 0.,
                ..Default::default()
            },
            filtered: wgpu::SamplerDescriptor {
                min_filter: FilterMode::Linear,
                mag_filter: FilterMode::Linear,
                mipmap_filter: MipmapFilterMode::Linear,
                anisotropy_clamp: max_anisotropy.clamp(1, 16),
                lod_max_clamp: (levels - 1) as f32,
                ..Default::default()
            },
        }
    }
}

/// Requested size at a raster refresh, independent of uniform uploads. Use
/// the longer of each pair of projected edges, including off-window portions.
/// Reuse the current raster while moving and sample mips for smaller views.
pub fn raster_size(camera: &Camera, max_side: u32) -> Option<(u32, u32)> {
    let tl = camera.project((0., 0.))?;
    let tr = camera.project((1., 0.))?;
    let bl = camera.project((0., 1.))?;
    let br = camera.project((1., 1.))?;
    let length = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).hypot(a.1 - b.1);
    let side = |a: f64, b: f64| (a.max(b).ceil() as u32).clamp(1, max_side.max(1));
    Some((
        side(length(tl, tr), length(bl, br)),
        side(length(tl, bl), length(tr, br)),
    ))
}

/// An optional pass over the presented target, between the panel and chrome.
/// The type parameters also let a recorder exercise the order without a GPU.
pub trait PostPass<E = wgpu::CommandEncoder, T = wgpu::TextureView> {
    fn record(&mut self, encoder: &mut E, target: &T);
}

pub struct PanelPass<E = wgpu::CommandEncoder, T = wgpu::TextureView> {
    post: Option<Box<dyn PostPass<E, T>>>,
}

impl<E, T> Default for PanelPass<E, T> {
    fn default() -> Self {
        Self { post: None }
    }
}

impl<E, T> PanelPass<E, T> {
    pub fn set_post_pass(&mut self, post: Option<Box<dyn PostPass<E, T>>>) {
        self.post = post;
    }

    /// The panel closure drops its render pass before the hook borrows the encoder.
    pub fn record(&mut self, encoder: &mut E, target: &T, panel: impl FnOnce(&mut E, &T)) {
        panel(encoder, target);
        if let Some(post) = &mut self.post {
            post.record(encoder, target);
        }
    }
}

#[cfg(test)]
mod tests;
