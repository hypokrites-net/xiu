//! A mesh of pixel-aligned spans can be uploaded once.
//! The drawer otherwise issues a separate GPU draw for every cell of a gradient or a blurred
//! shadow. Spans never overlap, so a see-through one still blends once with what is below it.

use crate::{DisplayItem, DisplayList, ImageDescriptor, ImageIndex, ImageRendering, MAX_IMAGES, Picture, Rect};

const MIN_SPANS: usize = 256;
/// The texels that the shortest run may use (see `picture`), so no one span needs them all.
const MAX_SPAN_AREA: f32 = 64. * MIN_SPANS as f32;

fn span(item: &DisplayItem) -> Option<Rect> {
    let DisplayItem::Rect {
        rect,
        color,
        radii: None,
    } = item
    else {
        return None;
    };
    (color.a > 0
        && rect.width > 0.
        && rect.height > 0.
        // A box this large is no cell. Below a gradient it would make the common picture too
        // large, and every cell would be drawn by itself again.
        && rect.width * rect.height <= MAX_SPAN_AREA
        // Keep all edge sums exact even for lists with very large coordinates.
        && [rect.x, rect.y, rect.width, rect.height].iter().all(|v| v.abs() <= 1_048_576. && v.fract() == 0.))
    .then_some(*rect)
}

// Within a row the spans must agree on both edges and never overlap. A new
// row must start below the previous one. Gaps stay transparent.
fn adjacent(a: &DisplayItem, b: &DisplayItem) -> bool {
    let (Some(a), Some(b)) = (span(a), span(b)) else {
        return false;
    };
    b.y >= a.y + a.height || (b.y == a.y && b.height == a.height && b.x >= a.x + a.width)
}

// At half-integral scale, pixel centres on shared edges belong to the
// following span. Bake that decision into device texels instead of relying
// on nearest sampling exactly on a texel boundary. Integer scales can
// reuse the smaller CSS grid.
fn picture(run: &[DisplayItem], side: u32, remaining: u64, scale: f32) -> Option<(Rect, Picture)> {
    let mut bounds = span(&run[0])?;
    for item in &run[1..] {
        let r = span(item)?;
        let right = (bounds.x + bounds.width).max(r.x + r.width);
        bounds.x = bounds.x.min(r.x);
        bounds.width = right - bounds.x;
        bounds.height = r.y + r.height - bounds.y;
    }
    let edge = |v: f32| (v * scale - 0.5).ceil();
    let left = edge(bounds.x);
    let top = edge(bounds.y);
    let width = (edge(bounds.x + bounds.width) - left) as u32;
    let height = (edge(bounds.y + bounds.height) - top) as u32;
    let area = u64::from(width) * u64::from(height);
    if width.max(height) > side || area > remaining || area > 64 * run.len() as u64 {
        return None;
    }
    let mut pixels = vec![0; area as usize * 4];
    for item in run {
        let DisplayItem::Rect { rect, color, .. } = item else {
            unreachable!()
        };
        let x = (edge(rect.x) - left) as usize;
        let y = (edge(rect.y) - top) as usize;
        let end = (edge(rect.x + rect.width) - left) as usize;
        for row in y..(edge(rect.y + rect.height) - top) as usize {
            let start = row * width as usize + x;
            pixels.as_chunks_mut::<4>().0[start..row * width as usize + end].fill([color.r, color.g, color.b, color.a]);
        }
    }
    let bounds = Rect::new(left / scale, top / scale, width as f32 / scale, height as f32 / scale);
    Some((bounds, Picture { width, height, pixels }))
}

pub(super) fn pack(list: &mut DisplayList, pictures: &mut Vec<Picture>, side: u32, scale: f32) {
    if list.items.len() < MIN_SPANS {
        return;
    }
    let scale = match scale {
        1.5 => scale,
        s if s.is_finite() && s >= 1. && s.fract() == 0. => 1.,
        _ => return,
    };
    // Keep all images together below the drawer's 64 MiB upload limit.
    let mut remaining = list.images.iter().fold(16_u64 << 20, |n, image| {
        n.saturating_sub(u64::from(image.width) * u64::from(image.height))
    });
    let mut transforms = 0usize;
    let mut written = 0;
    let mut start = 0;
    while start < list.items.len() {
        let run = list.items[start..].chunk_by(adjacent).next().unwrap();
        let count = run.len();
        match run[0] {
            DisplayItem::PushTransform { .. } => transforms += 1,
            DisplayItem::PopTransform => transforms = transforms.saturating_sub(1),
            _ => {}
        }
        if transforms == 0
            && count >= MIN_SPANS
            && list.images.len() < MAX_IMAGES
            && let Some((rect, picture)) = picture(run, side, remaining, scale)
        {
            let Picture { width, height, .. } = picture;
            remaining -= u64::from(width) * u64::from(height);
            let image = ImageIndex(list.images.len() as u32);
            list.images.push(ImageDescriptor {
                width,
                height,
                url: String::new(),
                media_type: None,
                fingerprint: None,
            });
            pictures.push(picture);
            list.items[written] = DisplayItem::Image {
                image,
                rect,
                rendering: ImageRendering::Pixelated,
            };
            written += 1;
        } else {
            for i in start..start + count {
                list.items.swap(i, written);
                written += 1;
            }
        }
        start += count;
    }
    list.items.truncate(written);
}
