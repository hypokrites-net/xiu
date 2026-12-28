//! GPU drawing shared by Xiu's terminal and page renderers.

mod device;
pub mod outline;
pub mod text;

#[cfg(feature = "display-list")]
mod drawer;
#[cfg(feature = "display-list")]
mod geometry;
#[cfg(feature = "display-list")]
mod page_text;
#[cfg(feature = "display-list")]
pub use drawer::page_strikes;
#[cfg(feature = "display-list")]
pub use drawer::{
    DrawError, DrawReport, Drawer, ImageSource, Index, Rgba8Image, Skipped, Spent, Stuck, Target,
    stuck,
};
#[cfg(feature = "display-list")]
pub use page_text::{PageGlyph, PageRasterizer};
/// Atlas types for callers using the headless drawer as their only Xiu dependency.
#[cfg(feature = "display-list")]
pub use xiu_glyphs::{Bitmap, GlyphCache, GlyphKey, Kind, SharedDevice};

pub use device::{HeadlessDevice, HeadlessError, find_adapter, headless_device};
pub use device::{anisotropy, device_descriptor, gpu_required, wgpu_backends};
