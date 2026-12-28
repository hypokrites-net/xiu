//! The pictures that stay on the graphics card from one frame to the next.
use super::IMAGE_BYTES;
use std::collections::HashMap;

struct Kept {
    view: wgpu::TextureView,
    bytes: u64,
    used: u64,
}

/// No more than a single frame may hold. The one that was not drawn for the longest time goes first.
#[derive(Default)]
pub(super) struct Pictures {
    kept: HashMap<u64, Kept>,
    bytes: u64,
    /// Counts every use.
    clock: u64,
}

impl Pictures {
    pub fn get(&mut self, name: u64) -> Option<wgpu::TextureView> {
        self.clock += 1;
        let kept = self.kept.get_mut(&name)?;
        kept.used = self.clock;
        Some(kept.view.clone())
    }

    pub fn keep(&mut self, name: u64, view: &wgpu::TextureView) {
        let bytes = super::texture_bytes(view.texture());
        self.clock += 1;
        while self.bytes + bytes > IMAGE_BYTES {
            let oldest = self.kept.iter().min_by_key(|(_, kept)| kept.used);
            let Some(name) = oldest.map(|(&name, _)| name) else {
                return;
            };
            self.bytes -= self.kept.remove(&name).unwrap().bytes;
        }
        let kept = Kept {
            view: view.clone(),
            bytes,
            used: self.clock,
        };
        self.bytes += bytes;
        if let Some(before) = self.kept.insert(name, kept) {
            self.bytes -= before.bytes;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Without an end to it, a page with many pictures would fill the card's memory.
    #[test]
    fn what_was_not_drawn_for_longest_makes_room() {
        let Some(gpu) = crate::headless_device() else {
            return;
        };
        let quarter = || {
            crate::drawer::texture(
                &gpu.device,
                "kept",
                [2048, 2048],
                wgpu::TextureFormat::Rgba8Unorm,
                wgpu::TextureUsages::TEXTURE_BINDING,
            )
            .create_view(&Default::default())
        };
        let mut pictures = Pictures::default();
        for name in 0..4 {
            pictures.keep(name, &quarter());
        }
        assert_eq!(pictures.bytes, IMAGE_BYTES);
        assert!(pictures.get(0).is_some());
        pictures.keep(4, &quarter());
        assert_eq!(pictures.bytes, IMAGE_BYTES);
        let there: Vec<_> = (0..5).map(|name| pictures.get(name).is_some()).collect();
        assert_eq!(there, [true, false, true, true, true]);
    }
}
