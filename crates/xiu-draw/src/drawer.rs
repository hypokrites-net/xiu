//! Display-list coordinates are CSS pixels. Prepared geometry and clip bounds are in
//! device pixels relative to the visible window. Cropped layer origins use that same space.
use lhtml_display_list::{Color, DisplayList, FormatVersion, ImageIndex, ValidationError};
use std::{
    collections::HashMap,
    fmt,
    time::{Duration, Instant},
};
use xiu_glyphs::{CacheError, GlyphCache, Kind, SharedDevice};

use crate::{
    geometry::{Bounds, Geometry},
    page_text::PageRasterizer,
    text::Text,
};
mod encode;
mod frame;
mod index;
pub use frame::page_strikes;
pub use frame::{Stuck, stuck};
pub use index::Index;
mod offscreen;
mod pictures;
#[cfg(test)]
mod tests;

/// RGBA8 rows from the upper left, tightly packed, straight alpha in sRGB space.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rgba8Image {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// The caller decodes images. Each referenced index is requested at most once per draw.
pub trait ImageSource {
    /// An image already uploaded by this drawer. It still counts against the frame budget.
    fn uploaded(&self, _index: ImageIndex) -> Option<&wgpu::TextureView> {
        None
    }

    /// A name for the pixels of an image, which no other pixels ever get. With one, a drawer uploads them once.
    fn name(&self, _index: ImageIndex) -> Option<u64> {
        None
    }

    fn image(&mut self, index: ImageIndex) -> Option<Rgba8Image>;
}

impl<F: FnMut(ImageIndex) -> Option<Rgba8Image>> ImageSource for F {
    fn image(&mut self, index: ImageIndex) -> Option<Rgba8Image> {
        self(index)
    }
}

impl ImageSource for () {
    fn image(&mut self, _: ImageIndex) -> Option<Rgba8Image> {
        None
    }
}

/// A window onto the document. The caller owns the frame, the encoder and the submission.
/// Supply an exact-size, single-sampled Rgba8Unorm or Bgra8Unorm attachment.
pub struct Target<'a> {
    pub encoder: &'a mut wgpu::CommandEncoder,
    pub view: &'a wgpu::TextureView,
    pub format: wgpu::TextureFormat,
    pub size: [u32; 2],
    /// Left, top, width and height in attachment pixels. None uses the full attachment.
    pub rect: Option<[u32; 4]>,
    /// Document coordinates in CSS pixels that map to the viewport's top-left corner.
    pub origin: [f32; 2],
    /// Replace the viewport's previous contents with this colour before painting.
    pub underlay: Option<Color>,
}

impl Target<'_> {
    fn viewport(&self) -> Result<Bounds, DrawError> {
        let [width, height] = self.size;
        let [x, y, w, h] = self.rect.unwrap_or([0, 0, width, height]);
        if w == 0 || h == 0 || w > width.saturating_sub(x) || h > height.saturating_sub(y) {
            return Err(DrawError::InvalidTarget);
        }
        Ok(Bounds { x, y, w, h })
    }
}

#[derive(Default, Debug, PartialEq, Eq)]
pub struct Skipped {
    pub missing_face: usize,
    pub missing_image: usize,
    pub atlas_full: usize,
    pub glyph_too_large: usize,
    /// Retained for callers tracking solid fallbacks. All current styles are supported.
    pub border_style_solid: usize,
    /// Image items refused for invalid decoded dimensions/data or the upload limit.
    pub image_limit: usize,
}

/// Where the processor's time for a draw went.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Spent {
    /// Looking for faults in the list.
    pub check: Duration,
    /// Finding the glyphs in the atlas, before anything is drawn.
    pub pin: Duration,
    /// Walking the list: shapes, clips, layers and new glyphs, without the pictures.
    pub prepare: Duration,
    /// Getting the pictures and uploading them.
    pub pictures: Duration,
    /// Recording the passes, with their uploads.
    pub encode: Duration,
}

#[derive(Default, Debug, PartialEq, Eq)]
pub struct DrawReport {
    pub spent: Spent,
    /// GPU draw calls, including mask generation and layer composites.
    pub draws: usize,
    /// Render passes, those for the masks and layers among them.
    pub passes: usize,
    /// Atlas binding runs emitted by the page text pipeline.
    pub batches: usize,
    /// Nonempty groups composited, for their opacity or the polygon that cuts them.
    pub layers: usize,
    pub skipped: Skipped,
    pub atlas_misses: usize,
}

#[derive(Debug)]
pub enum DrawError {
    InvalidList(ValidationError),
    /// A format this drawer was not written for: what it leaves out could change the picture.
    UnknownVersion(FormatVersion),
    /// An item this drawer has no drawing for.
    UnknownItem,
    InvalidScale,
    InvalidTarget,
    TargetTooLarge,
    Budget(&'static str),
    Cache(CacheError),
    Readback(String),
}

impl fmt::Display for DrawError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidList(e) => write!(f, "invalid display list: {e}"),
            Self::UnknownVersion(v) => write!(f, "unknown display list version {v}"),
            Self::UnknownItem => f.write_str("unknown display list item"),
            Self::InvalidScale => f.write_str("scale must be finite and positive"),
            Self::InvalidTarget => f.write_str("invalid page target format, origin or size"),
            Self::TargetTooLarge => f.write_str("page target exceeds dimension or pixel limit"),
            Self::Budget(resource) => write!(f, "page exceeds {resource} budget"),
            Self::Cache(e) => write!(f, "glyph cache: {e:?}"),
            Self::Readback(e) => write!(f, "page readback: {e}"),
        }
    }
}
impl std::error::Error for DrawError {}
impl From<CacheError> for DrawError {
    fn from(e: CacheError) -> Self {
        Self::Cache(e)
    }
}

/// The validation of a list does not look at its version.
fn check_list(list: &DisplayList) -> Result<(), DrawError> {
    if !FormatVersion::CURRENT.reads(list.version) {
        return Err(DrawError::UnknownVersion(list.version));
    }
    list.validate().map_err(DrawError::InvalidList)
}

const MAX_PIXELS: u64 = 32 * 1024 * 1024;
const IMAGE_BYTES: u64 = 64 << 20;
const LAYER_BYTES: u64 = 256 << 20;
/// Of the polygons in one picture, see `Cut::work`: 30 as large as a screen of 1920 × 1080.
const CUT_WORK: u64 = 64 << 20;
const INSTANCE_BYTES: usize = 16 << 20;
const PAGE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const MASK_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;

/// Device-local pipelines. A drawer can record multiple pages into one command encoder.
/// Call begin_frame on the shared glyph cache before pinning either consumer and submit
/// all their commands before advancing that cache again.
pub struct Drawer {
    device: SharedDevice,
    queue: wgpu::Queue,
    geometry: HashMap<wgpu::TextureFormat, Geometry>,
    text: HashMap<wgpu::TextureFormat, Text>,
    atlas: Option<wgpu::TextureView>,
    pictures: pictures::Pictures,
    /// The masks and layers of the last frame alone, for one that needs the same sizes.
    surfaces: Vec<wgpu::TextureView>,
    /// Each clip has a mask of the whole window, and its own scissor, for a comparison.
    #[cfg(test)]
    plain: bool,
}

impl Drawer {
    pub fn new(device: &SharedDevice, queue: &wgpu::Queue) -> Self {
        Self {
            device: device.clone(),
            queue: queue.clone(),
            geometry: HashMap::new(),
            text: HashMap::new(),
            atlas: None,
            pictures: pictures::Pictures::default(),
            surfaces: Vec::new(),
            #[cfg(test)]
            plain: false,
        }
    }

    fn plain(&self) -> bool {
        #[cfg(test)]
        return self.plain;
        #[cfg(not(test))]
        false
    }

    /// Validate, pin existing glyphs, prepare missing resources, then record in list order.
    /// The caller keeps terminal and page placements pinned through submission.
    pub fn draw(
        &mut self,
        list: &DisplayList,
        scale: f32,
        cache: &mut GlyphCache,
        rasterizer: &mut dyn PageRasterizer,
        images: &mut dyn ImageSource,
        target: Target<'_>,
    ) -> Result<DrawReport, DrawError> {
        self.draw_near(list, None, scale, cache, rasterizer, images, target)
    }

    /// The same picture as from `draw`. With an index made from this very list at this scale, only what is near the
    /// window costs time. Counts in the report are then of that alone.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_near(
        &mut self,
        list: &DisplayList,
        index: Option<&Index>,
        scale: f32,
        cache: &mut GlyphCache,
        rasterizer: &mut dyn PageRasterizer,
        images: &mut dyn ImageSource,
        target: Target<'_>,
    ) -> Result<DrawReport, DrawError> {
        let start = Instant::now();
        let index = index.filter(|index| index.fits(list, scale));
        if index.is_none() {
            check_list(list)?;
        }
        let check = start.elapsed();
        Self::check_size(scale, target.size)?;
        if target.size.iter().any(|&side| side > self.side_limit()) {
            return Err(DrawError::TargetTooLarge);
        }
        if !target.origin.iter().all(|x| x.is_finite())
            || !matches!(
                target.format,
                wgpu::TextureFormat::Rgba8Unorm | wgpu::TextureFormat::Bgra8Unorm
            )
        {
            return Err(DrawError::InvalidTarget);
        }
        let viewport = target.viewport()?;
        let root = crate::geometry::Affine::root(scale, target.origin, [viewport.x, viewport.y]);
        let mut frame = self.prepare(
            list,
            index,
            scale,
            cache,
            rasterizer,
            images,
            viewport,
            target.rect.and(target.underlay),
            root,
            target.origin,
        )?;
        frame.report.spent.check = check;
        let start = Instant::now();
        frame.budget(viewport)?;
        self.encode(&mut frame, cache, target, viewport);
        frame.report.spent.encode = start.elapsed();
        Ok(frame.report)
    }

    /// A short list over what was just drawn, such as a scroll bar. It has no letters and no pictures.
    pub fn draw_over(
        &mut self,
        list: &DisplayList,
        scale: f32,
        cache: &mut GlyphCache,
        target: Target<'_>,
    ) -> Result<DrawReport, DrawError> {
        // The next frame of the page needs them again.
        let surfaces = std::mem::take(&mut self.surfaces);
        let report = self.draw(list, scale, cache, &mut (), &mut (), target);
        self.surfaces = surfaces;
        report
    }

    // One document preparation, even when readback needs several attachments.
    #[allow(clippy::too_many_arguments)]
    fn prepare(
        &mut self,
        list: &DisplayList,
        index: Option<&Index>,
        scale: f32,
        cache: &mut GlyphCache,
        rasterizer: &mut dyn PageRasterizer,
        images: &mut dyn ImageSource,
        viewport: Bounds,
        underlay: Option<Color>,
        root: crate::geometry::Affine,
        origin: [f32; 2],
    ) -> Result<frame::Frame, DrawError> {
        let atlas = cache.view(&self.device, Kind::Mask)?;
        if self.atlas.as_ref() != Some(atlas) {
            self.atlas = Some(atlas.clone());
            self.text.clear();
        }
        let start = Instant::now();
        let walk = || index::Walk::new(list, index, root, origin, viewport);
        let pinned = frame::pin(&self.device, cache, list, walk(), rasterizer, scale)?;
        let pin = start.elapsed();
        let mut frame = frame::Frame::prepare(
            self,
            list,
            walk(),
            cache,
            rasterizer,
            images,
            viewport,
            underlay,
            pinned,
        )?;
        let spent = &mut frame.report.spent;
        spent.pin = pin;
        spent.prepare = start.elapsed() - pin - spent.pictures;
        Ok(frame)
    }

    fn side_limit(&self) -> u32 {
        self.device.limits().max_texture_dimension_2d.min(8192)
    }

    fn check_size(scale: f32, [w, h]: [u32; 2]) -> Result<(), DrawError> {
        if !scale.is_finite() || scale <= 0. {
            return Err(DrawError::InvalidScale);
        }
        if w == 0 || h == 0 {
            return Err(DrawError::InvalidTarget);
        }
        if u64::from(w) * u64::from(h) > MAX_PIXELS {
            return Err(DrawError::TargetTooLarge);
        }
        Ok(())
    }

    fn geometry(&mut self, format: wgpu::TextureFormat) -> &Geometry {
        self.geometry
            .entry(format)
            .or_insert_with(|| Geometry::new(&self.device, format))
    }
}

/// Of a picture with four bytes for a pixel.
fn texture_bytes(texture: &wgpu::Texture) -> u64 {
    u64::from(texture.width()) * u64::from(texture.height()) * 4
}

fn texture(
    device: &wgpu::Device,
    label: &str,
    [width, height]: [u32; 2],
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    })
}
