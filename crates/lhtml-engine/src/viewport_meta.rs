//! Parsing and resolving `<meta name="viewport">` content.
//!
//! [`ViewportMeta::parse`] and [`ViewportMeta::resolve`] are pure: they turn a `content`
//! string into typed values and, given the host viewport size, into a layout viewport size
//! and scale. `apply` reads the document's first viewport meta for
//! [`crate::Engine::load`] and [`crate::Engine::set_viewport`] when the host sets
//! [`crate::Viewport::honor_viewport_meta`]; otherwise the host viewport is laid out as is.
//!
//! Grammar: comma- or semicolon-separated `key=value` pairs. Keys and the
//! `device-width`, `device-height` and `user-scalable` values are ASCII
//! case-insensitive, and surrounding whitespace is ignored. Unknown keys,
//! segments without `=` and values that are not finite positive numbers
//! are dropped; a dropped duplicate does not clear an earlier valid value,
//! and the last valid value for a key wins.

/// The smallest scale a resolved viewport may use.
pub const MIN_SCALE: f32 = 0.1;
/// The largest scale a resolved viewport may use.
pub const MAX_SCALE: f32 = 10.0;
/// Host width used only when the host width is not finite and positive.
pub const FALLBACK_HOST_WIDTH: f32 = 980.0;
/// Host height used only when the host height is not finite and positive.
pub const FALLBACK_HOST_HEIGHT: f32 = 600.0;

/// The `width` value of a viewport meta element.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ViewportWidth {
    /// `device-width`: the host viewport width, divided by the scale.
    DeviceWidth,
    /// A fixed layout width in CSS px.
    Length(f32),
}

/// The `height` value of a viewport meta element.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ViewportHeight {
    /// `device-height`: the host viewport height, divided by the scale.
    DeviceHeight,
    /// A fixed layout height in CSS px.
    Length(f32),
}

/// A parsed `<meta name="viewport">` content string.
///
/// Every field is `None` when the key was absent or its value was dropped
/// as invalid, so the default value is the empty meta element.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ViewportMeta {
    pub width: Option<ViewportWidth>,
    pub height: Option<ViewportHeight>,
    pub initial_scale: Option<f32>,
    pub minimum_scale: Option<f32>,
    pub maximum_scale: Option<f32>,
    /// `user-scalable`: stored for the host; it does not change the
    /// initial scale or layout size resolved here.
    pub user_scalable: Option<bool>,
}

/// The layout viewport size and scale resolved from a [`ViewportMeta`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ResolvedViewport {
    /// Layout viewport width in CSS px.
    pub layout_width: f32,
    /// Layout viewport height in CSS px.
    pub layout_height: f32,
    /// Scale of the visual viewport against the layout viewport.
    pub scale: f32,
}

impl ViewportMeta {
    /// Parses a viewport meta `content` string; see the module docs for
    /// the grammar and for what is dropped.
    pub fn parse(content: &str) -> ViewportMeta {
        let mut meta = ViewportMeta::default();
        for segment in content.split([',', ';']) {
            let Some((key, value)) = segment.split_once('=') else {
                continue;
            };
            let key = key.trim().to_ascii_lowercase();
            let value = value.trim();
            match key.as_str() {
                "width" => {
                    if let Some(width) = parse_width(value) {
                        meta.width = Some(width);
                    }
                }
                "height" => {
                    if let Some(height) = parse_height(value) {
                        meta.height = Some(height);
                    }
                }
                "initial-scale" => {
                    if let Some(scale) = parse_positive(value) {
                        meta.initial_scale = Some(scale);
                    }
                }
                "minimum-scale" => {
                    if let Some(scale) = parse_positive(value) {
                        meta.minimum_scale = Some(scale);
                    }
                }
                "maximum-scale" => {
                    if let Some(scale) = parse_positive(value) {
                        meta.maximum_scale = Some(scale);
                    }
                }
                "user-scalable" => {
                    if let Some(scalable) = parse_user_scalable(value) {
                        meta.user_scalable = Some(scalable);
                    }
                }
                _ => {}
            }
        }
        meta
    }

    /// The lower scale bound: `minimum-scale`, or [`MIN_SCALE`], clamped
    /// to [`MIN_SCALE`]..=[`MAX_SCALE`].
    pub fn effective_minimum_scale(&self) -> f32 {
        positive_or_none(self.minimum_scale)
            .unwrap_or(MIN_SCALE)
            .clamp(MIN_SCALE, MAX_SCALE)
    }

    /// The upper scale bound: `maximum-scale`, or [`MAX_SCALE`], clamped
    /// to [`MIN_SCALE`]..=[`MAX_SCALE`].
    pub fn effective_maximum_scale(&self) -> f32 {
        positive_or_none(self.maximum_scale)
            .unwrap_or(MAX_SCALE)
            .clamp(MIN_SCALE, MAX_SCALE)
    }

    /// Clamps `scale` to the effective bounds. A minimum above the
    /// maximum swaps the bounds, so the range is never empty; a NaN
    /// scale becomes 1 clamped to the range, and an infinite scale
    /// becomes the nearer bound.
    pub fn clamp_scale(&self, scale: f32) -> f32 {
        let (lo, hi) = self.scale_range();
        if scale.is_nan() {
            1.0_f32.clamp(lo, hi)
        } else if scale == f32::INFINITY {
            hi
        } else if scale == f32::NEG_INFINITY {
            lo
        } else {
            scale.clamp(lo, hi)
        }
    }

    fn scale_range(&self) -> (f32, f32) {
        let lo = self.effective_minimum_scale();
        let hi = self.effective_maximum_scale();
        if lo <= hi { (lo, hi) } else { (hi, lo) }
    }

    /// Resolves the layout viewport for a host viewport of
    /// `host_width` by `host_height` CSS px.
    ///
    /// A fixed `width` is the layout width and the scale is
    /// `initial-scale` if given, else the host width divided by it.
    /// Otherwise the scale is `initial-scale` if given, else 1, and the
    /// layout width is the host width divided by the clamped scale.
    /// The layout height is a fixed `height` if given, else the host
    /// height divided by the clamped scale. A host size that is not
    /// finite and positive falls back to [`FALLBACK_HOST_WIDTH`] by
    /// [`FALLBACK_HOST_HEIGHT`].
    pub fn resolve(&self, host_width: f32, host_height: f32) -> ResolvedViewport {
        let host_width = sane_host_size(host_width, FALLBACK_HOST_WIDTH);
        let host_height = sane_host_size(host_height, FALLBACK_HOST_HEIGHT);
        let width = match self.width {
            Some(ViewportWidth::DeviceWidth) => Some(ViewportWidth::DeviceWidth),
            Some(ViewportWidth::Length(w)) if w.is_finite() && w > 0.0 => Some(ViewportWidth::Length(w)),
            _ => None,
        };
        let height = match self.height {
            Some(ViewportHeight::DeviceHeight) => Some(ViewportHeight::DeviceHeight),
            Some(ViewportHeight::Length(h)) if h.is_finite() && h > 0.0 => Some(ViewportHeight::Length(h)),
            _ => None,
        };
        let initial_scale = positive_or_none(self.initial_scale);
        let tentative_scale = match (width, initial_scale) {
            (Some(ViewportWidth::Length(_)), Some(s)) => s,
            (Some(ViewportWidth::Length(w)), None) => host_width / w,
            (_, Some(s)) => s,
            (_, None) => 1.0,
        };
        let scale = self.clamp_scale(tentative_scale);
        let layout_width = match width {
            Some(ViewportWidth::Length(w)) => w,
            _ => host_width / scale,
        };
        let layout_height = match height {
            Some(ViewportHeight::Length(h)) => h,
            _ => host_height / scale,
        };
        ResolvedViewport {
            layout_width,
            layout_height,
            scale,
        }
    }
}

/// Resolves `meta` for a host viewport; see [`ViewportMeta::resolve`].
pub fn resolve_viewport(meta: &ViewportMeta, host_width: f32, host_height: f32) -> ResolvedViewport {
    meta.resolve(host_width, host_height)
}

fn parse_width(value: &str) -> Option<ViewportWidth> {
    if value.eq_ignore_ascii_case("device-width") {
        Some(ViewportWidth::DeviceWidth)
    } else {
        parse_positive(value).map(ViewportWidth::Length)
    }
}

fn parse_height(value: &str) -> Option<ViewportHeight> {
    if value.eq_ignore_ascii_case("device-height") {
        Some(ViewportHeight::DeviceHeight)
    } else {
        parse_positive(value).map(ViewportHeight::Length)
    }
}

fn parse_positive(value: &str) -> Option<f32> {
    match value.parse::<f32>() {
        Ok(n) if n.is_finite() && n > 0.0 => Some(n),
        _ => None,
    }
}

fn parse_user_scalable(value: &str) -> Option<bool> {
    if value.eq_ignore_ascii_case("yes") || value.eq_ignore_ascii_case("true") || value == "1" {
        Some(true)
    } else if value.eq_ignore_ascii_case("no") || value.eq_ignore_ascii_case("false") || value == "0" {
        Some(false)
    } else {
        None
    }
}

fn positive_or_none(value: Option<f32>) -> Option<f32> {
    match value {
        Some(n) if n.is_finite() && n > 0.0 => Some(n),
        _ => None,
    }
}

fn sane_host_size(value: f32, fallback: f32) -> f32 {
    if value.is_finite() && value > 0.0 {
        value
    } else {
        fallback
    }
}

/// The layout viewport and scale for `host`: the size the document's first
/// `<meta name="viewport" content>` resolves to when the host honours the tag, else `host`
/// at scale 1. The name is ASCII case-insensitive; a meta without `content` is skipped.
pub(crate) fn apply(document: &lhtml_dom::Document, host: crate::Viewport) -> (crate::Viewport, f32) {
    if !host.honor_viewport_meta {
        return (host, 1.0);
    }
    let content = document
        .descendants(lhtml_dom::NodeId::DOCUMENT)
        .filter(|&n| document.is_html_element(n, "meta"))
        .filter(|&n| {
            document
                .attr(n, "name")
                .is_some_and(|v| v.trim().eq_ignore_ascii_case("viewport"))
        })
        .find_map(|n| document.attr(n, "content"));
    let Some(content) = content else {
        return (host, 1.0);
    };
    let resolved = ViewportMeta::parse(content).resolve(host.width, host.height);
    let layout = crate::Viewport {
        width: resolved.layout_width,
        height: resolved.layout_height,
        ..host
    };
    (layout, resolved.scale)
}
